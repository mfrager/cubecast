//! Maps catalog resources to external data sources and looks them up.
//!
//! A [`ResourceMapping`] targets one resource or a whole collection. At lookup
//! time a collection mapping is expanded through the catalog, a key is derived
//! per resource, and the configured [`LookupProvider`] is called. Providers are
//! pluggable: SQL is represented by [`SqlSource`] and executed through a
//! host-supplied [`SqlExecutor`], so this crate carries no database driver.
//!
//! Mappings are themselves catalog entities and are persisted as RDF. Lookups
//! are policy-checked by default: every expanded target must be readable by the
//! catalog manager's authenticated principal.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use ontology_core::model::GraphName;
use serde::{Deserialize, Serialize};

use crate::catalog::CatalogManager;
use crate::entity::{Entity, EntityNode};
use crate::model::Collection;
use crate::policy::READ_ACTION;
use crate::vocab;

/// What a mapping applies to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "camelCase")]
pub enum MappingTarget {
    /// One catalog resource.
    Resource {
        /// Resource IRI.
        resource: Id,
    },
    /// Every member of a collection, expanded at lookup time.
    Collection {
        /// Collection IRI.
        collection: Id,
    },
}

/// How the external key is derived from a resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "selector", rename_all = "camelCase")]
pub enum KeySelector {
    /// The resource IRI's local name.
    LocalName,
    /// A catalog property value (prefer an IRI's local name).
    Property {
        /// Property IRI.
        property: Id,
    },
    /// A fixed key, shared by every target.
    Constant {
        /// Key text.
        value: String,
    },
}

/// A SQL source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqlSource {
    /// Driver label, e.g. `postgres`, `sqlite`, `mysql`.
    pub driver: String,
    /// Connection reference or DSN identifier. Never a password.
    pub connection: String,
    /// Table or view, when no query override is supplied.
    pub relation: Option<String>,
    /// Optional `SELECT` with a single `?` key placeholder.
    pub query: Option<String>,
    /// Key column used by the generated query.
    pub key_column: String,
    /// Selected columns; empty means `*`.
    pub columns: Vec<String>,
}

impl SqlSource {
    /// Creates a table-backed SQL source.
    #[must_use]
    pub fn table(
        driver: impl Into<String>,
        connection: impl Into<String>,
        relation: impl Into<String>,
        key_column: impl Into<String>,
    ) -> Self {
        Self {
            driver: driver.into(),
            connection: connection.into(),
            relation: Some(relation.into()),
            query: None,
            key_column: key_column.into(),
            columns: Vec::new(),
        }
    }
}

/// An HTTP source; the host supplies the provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpSource {
    /// Base URL.
    pub base_url: String,
    /// Path template with `{key}` and optional `{limit}`.
    pub path_template: String,
}

/// An object-storage source resolved by [`ObjectReferenceProvider`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectSource {
    /// Base URI, e.g. `s3://acme-data/customers`.
    pub base: String,
    /// Key template with `{key}`.
    pub key_template: String,
}

/// A host-directory source; the host supplies the provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesystemSource {
    /// Root directory.
    pub root: String,
    /// Path template with `{key}`.
    pub path_template: String,
}

/// A custom source described by a protocol and opaque settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomSource {
    /// Protocol name matched against a [`LookupProvider`].
    pub protocol: String,
    /// Provider-specific settings.
    pub spec: BTreeMap<String, String>,
}

/// An external data source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "camelCase")]
pub enum ExternalSource {
    /// A relational database.
    Sql(SqlSource),
    /// An HTTP endpoint.
    Http(HttpSource),
    /// An object-storage prefix.
    Object(ObjectSource),
    /// A host directory.
    Filesystem(FilesystemSource),
    /// A source understood by a host provider.
    Custom(CustomSource),
}

impl ExternalSource {
    /// Protocol name used to find a provider.
    #[must_use]
    pub fn protocol(&self) -> &str {
        match self {
            Self::Sql(_) => "sql",
            Self::Http(_) => "http",
            Self::Object(_) => "object",
            Self::Filesystem(_) => "filesystem",
            Self::Custom(source) => &source.protocol,
        }
    }
}

/// A column-to-property mapping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldMapping {
    /// External column name.
    pub column: String,
    /// Catalog property IRI.
    pub property: Id,
}

/// A mapping from catalog resources to an external source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceMapping {
    /// Mapping IRI.
    pub id: Id,
    /// Display name.
    pub name: Option<String>,
    /// Target resources or collection.
    pub target: MappingTarget,
    /// Key derivation.
    pub key: KeySelector,
    /// External source.
    pub source: ExternalSource,
    /// Row columns copied back onto the resource.
    pub fields: Vec<FieldMapping>,
    /// Per-target row limit.
    pub limit: usize,
}

impl ResourceMapping {
    /// Creates a mapping with no fields and a limit of 100.
    #[must_use]
    pub fn new(id: Id, target: MappingTarget, key: KeySelector, source: ExternalSource) -> Self {
        Self {
            id,
            name: None,
            target,
            key,
            source,
            fields: Vec::new(),
            limit: 100,
        }
    }

    /// Maps a result row onto catalog properties.
    #[must_use]
    pub fn apply_fields(&self, record: &ExternalRecord) -> BTreeMap<Id, Vec<String>> {
        let mut properties: BTreeMap<Id, Vec<String>> = BTreeMap::new();
        for field in &self.fields {
            if let Some(value) = record.values.get(&field.column) {
                properties
                    .entry(field.property.clone())
                    .or_default()
                    .push(value.clone());
            }
        }
        properties
    }
}

impl Entity for ResourceMapping {
    fn id(&self) -> &Id {
        &self.id
    }

    fn class(&self) -> Id {
        vocab::RESOURCE_MAPPING.clone()
    }

    fn to_node(&self) -> EntityNode {
        let mut node = EntityNode::new(self.id.clone(), self.class())
            .with_integer(&vocab::LOOKUP_LIMIT, self.limit as i64)
            .with_text(&vocab::SOURCE_KIND, self.source.protocol());
        if let Some(name) = &self.name {
            node = node.with_text(&vocab::DCT_TITLE_ID, name);
        }
        match &self.target {
            MappingTarget::Resource { resource } => {
                node = node.with_iri(&vocab::TARGET_RESOURCE, resource.clone());
            }
            MappingTarget::Collection { collection } => {
                node = node.with_iri(&vocab::TARGET_COLLECTION, collection.clone());
            }
        }
        match &self.key {
            KeySelector::LocalName => {
                node = node.with_text(&vocab::KEY_SELECTOR, "local-name");
            }
            KeySelector::Property { property } => {
                node = node
                    .with_text(&vocab::KEY_SELECTOR, "property")
                    .with_iri(&vocab::KEY_PROPERTY, property.clone());
            }
            KeySelector::Constant { value } => {
                node = node
                    .with_text(&vocab::KEY_SELECTOR, "constant")
                    .with_text(&vocab::KEY_VALUE, value);
            }
        }
        node = match &self.source {
            ExternalSource::Sql(source) => {
                let mut node = node
                    .with_text(&vocab::SOURCE_DRIVER, &source.driver)
                    .with_text(&vocab::SOURCE_CONNECTION, &source.connection)
                    .with_text(&vocab::KEY_COLUMN, &source.key_column);
                if let Some(relation) = &source.relation {
                    node = node.with_text(&vocab::SOURCE_RELATION, relation);
                }
                if let Some(query) = &source.query {
                    node = node.with_text(&vocab::SOURCE_QUERY, query);
                }
                for column in &source.columns {
                    node = node.with_text(&vocab::SOURCE_SPEC, format!("column={column}"));
                }
                node
            }
            ExternalSource::Http(source) => node
                .with_text(&vocab::SOURCE_BASE, &source.base_url)
                .with_text(&vocab::PATH_TEMPLATE, &source.path_template),
            ExternalSource::Object(source) => node
                .with_text(&vocab::SOURCE_BASE, &source.base)
                .with_text(&vocab::PATH_TEMPLATE, &source.key_template),
            ExternalSource::Filesystem(source) => node
                .with_text(&vocab::SOURCE_BASE, &source.root)
                .with_text(&vocab::PATH_TEMPLATE, &source.path_template),
            ExternalSource::Custom(source) => {
                let mut node = node.with_text(&vocab::SOURCE_DRIVER, &source.protocol);
                for (name, value) in &source.spec {
                    node = node.with_text(&vocab::SOURCE_SPEC, format!("{name}={value}"));
                }
                node
            }
        };
        for field in &self.fields {
            node = node.with_text(
                &vocab::FIELD_MAPPING,
                format!("{}={}", field.column, field.property),
            );
        }
        node
    }
}

impl TryFrom<&EntityNode> for ResourceMapping {
    type Error = Error;

    fn try_from(node: &EntityNode) -> Result<Self> {
        if node.class != *vocab::RESOURCE_MAPPING {
            return Err(Error::validation(format!("{} is not a mapping", node.id)));
        }
        let resource = node.iri(&vocab::TARGET_RESOURCE);
        let collection = node.iri(&vocab::TARGET_COLLECTION);
        let target = match (resource, collection) {
            (Some(resource), None) => MappingTarget::Resource {
                resource: resource.clone(),
            },
            (None, Some(collection)) => MappingTarget::Collection {
                collection: collection.clone(),
            },
            _ => {
                return Err(Error::validation(format!(
                    "mapping {} must target exactly one resource or collection",
                    node.id
                )));
            }
        };
        let key = match node.text(&vocab::KEY_SELECTOR).unwrap_or("local-name") {
            "local-name" => KeySelector::LocalName,
            "property" => KeySelector::Property {
                property: node.iri(&vocab::KEY_PROPERTY).cloned().ok_or_else(|| {
                    Error::validation(format!("mapping {} has no key property", node.id))
                })?,
            },
            "constant" => KeySelector::Constant {
                value: node.text(&vocab::KEY_VALUE).unwrap_or_default().to_owned(),
            },
            other => {
                return Err(Error::validation(format!(
                    "unknown key selector {other:?} on {}",
                    node.id
                )));
            }
        };
        let kind = node
            .text(&vocab::SOURCE_KIND)
            .ok_or_else(|| Error::validation(format!("mapping {} has no source kind", node.id)))?;
        let base = node
            .text(&vocab::SOURCE_BASE)
            .unwrap_or_default()
            .to_owned();
        let template = node
            .text(&vocab::PATH_TEMPLATE)
            .unwrap_or_default()
            .to_owned();
        let source = match kind {
            "sql" => {
                let mut columns: Vec<String> = node
                    .properties
                    .iter()
                    .filter(|(predicate, _)| predicate == &*vocab::SOURCE_SPEC)
                    .filter_map(|(_, value)| match value {
                        crate::entity::PropertyValue::Text { value } => {
                            value.strip_prefix("column=").map(str::to_owned)
                        }
                        _ => None,
                    })
                    .collect();
                columns.sort();
                columns.dedup();
                ExternalSource::Sql(SqlSource {
                    driver: node
                        .text(&vocab::SOURCE_DRIVER)
                        .unwrap_or("generic")
                        .to_owned(),
                    connection: node
                        .text(&vocab::SOURCE_CONNECTION)
                        .unwrap_or_default()
                        .to_owned(),
                    relation: node.text(&vocab::SOURCE_RELATION).map(str::to_owned),
                    query: node.text(&vocab::SOURCE_QUERY).map(str::to_owned),
                    key_column: node.text(&vocab::KEY_COLUMN).unwrap_or_default().to_owned(),
                    columns,
                })
            }
            "http" => ExternalSource::Http(HttpSource {
                base_url: base,
                path_template: template,
            }),
            "object" => ExternalSource::Object(ObjectSource {
                base,
                key_template: template,
            }),
            "filesystem" => ExternalSource::Filesystem(FilesystemSource {
                root: base,
                path_template: template,
            }),
            other => ExternalSource::Custom(CustomSource {
                protocol: node.text(&vocab::SOURCE_DRIVER).unwrap_or(other).to_owned(),
                spec: node
                    .properties
                    .iter()
                    .filter(|(predicate, _)| predicate == &*vocab::SOURCE_SPEC)
                    .filter_map(|(_, value)| match value {
                        crate::entity::PropertyValue::Text { value } => value
                            .split_once('=')
                            .map(|(name, setting)| (name.to_owned(), setting.to_owned())),
                        _ => None,
                    })
                    .collect(),
            }),
        };
        let mut fields: Vec<FieldMapping> = node
            .properties
            .iter()
            .filter(|(predicate, _)| predicate == &*vocab::FIELD_MAPPING)
            .filter_map(|(_, value)| match value {
                crate::entity::PropertyValue::Text { value } => {
                    let (column, property) = value.split_once('=')?;
                    let property = Id::new(property).ok()?;
                    Some(FieldMapping {
                        column: column.to_owned(),
                        property,
                    })
                }
                _ => None,
            })
            .collect();
        fields.sort_by(|left, right| left.column.cmp(&right.column));
        Ok(Self {
            id: node.id.clone(),
            name: node.text(&vocab::DCT_TITLE_ID).map(str::to_owned),
            target,
            key,
            source,
            fields,
            limit: node
                .integer(&vocab::LOOKUP_LIMIT)
                .unwrap_or(100)
                .clamp(1, 10_000) as usize,
        })
    }
}

/// One external result row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalRecord {
    /// Column or field values.
    pub values: BTreeMap<String, String>,
}

/// Executes SQL for [`SqlLookupProvider`].
///
/// The crate does not ship a driver. Hosts implement this once for their
/// database library; generated statements use a single `?` key placeholder.
#[async_trait]
pub trait SqlExecutor: Send + Sync {
    /// Executes `sql` on `connection` with `params`.
    ///
    /// # Errors
    ///
    /// Returns an error when the connection or statement fails.
    async fn query(
        &self,
        connection: &str,
        sql: &str,
        params: &[String],
    ) -> Result<Vec<ExternalRecord>>;
}

/// Looks up an external source for one key.
#[async_trait]
pub trait LookupProvider: Send + Sync {
    /// Protocol this provider serves.
    fn protocol(&self) -> &'static str;

    /// Performs the lookup.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unsupported`] when the source is not this provider's
    /// kind, or an execution failure.
    async fn lookup(
        &self,
        source: &ExternalSource,
        key: &str,
        limit: usize,
    ) -> Result<Vec<ExternalRecord>>;
}

/// A provider backed by a [`SqlExecutor`].
pub struct SqlLookupProvider {
    executor: Arc<dyn SqlExecutor>,
}

impl SqlLookupProvider {
    /// Creates a provider.
    #[must_use]
    pub fn new(executor: Arc<dyn SqlExecutor>) -> Self {
        Self { executor }
    }
}

#[async_trait]
impl LookupProvider for SqlLookupProvider {
    fn protocol(&self) -> &'static str {
        "sql"
    }

    async fn lookup(
        &self,
        source: &ExternalSource,
        key: &str,
        limit: usize,
    ) -> Result<Vec<ExternalRecord>> {
        let ExternalSource::Sql(source) = source else {
            return Err(Error::Unsupported {
                operation: "sql lookup for a non-SQL source".to_owned(),
            });
        };
        let sql = build_sql(source, limit)?;
        self.executor
            .query(&source.connection, &sql, &[key.to_owned()])
            .await
    }
}

/// Renders the `SELECT` used for a SQL lookup.
///
/// A query override is used verbatim and must contain one `?` placeholder.
/// Generated identifiers are restricted to letters, digits, `_`, `$`, and
/// schema-qualified dots, then double-quoted.
///
/// # Errors
///
/// Returns [`Error::Validation`] for a missing relation or an unsafe
/// identifier.
pub fn build_sql(source: &SqlSource, limit: usize) -> Result<String> {
    let limit = limit.clamp(1, 10_000);
    if let Some(query) = &source.query {
        if !query.contains('?') {
            return Err(Error::validation(
                "a SQL query override must contain one '?' key placeholder",
            ));
        }
        if query.trim_end().ends_with(';') {
            return Err(Error::validation(
                "a SQL query override must not end with a semicolon",
            ));
        }
        return Ok(format!("{query} LIMIT {limit}"));
    }
    let relation = source
        .relation
        .as_deref()
        .ok_or_else(|| Error::validation("a SQL source needs either a relation or a query"))?;
    let relation = quote_qualified(relation)?;
    let columns = if source.columns.is_empty() {
        "*".to_owned()
    } else {
        source
            .columns
            .iter()
            .map(|column| quote_identifier(column))
            .collect::<Result<Vec<_>>>()?
            .join(", ")
    };
    let key = quote_identifier(&source.key_column)?;
    Ok(format!(
        "SELECT {columns} FROM {relation} WHERE {key} = ? LIMIT {limit}"
    ))
}

fn quote_qualified(value: &str) -> Result<String> {
    value
        .split('.')
        .map(quote_identifier)
        .collect::<Result<Vec<_>>>()
        .map(|parts| parts.join("."))
}

fn quote_identifier(value: &str) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '$'))
    {
        return Err(Error::validation(format!(
            "unsafe SQL identifier {value:?}"
        )));
    }
    Ok(format!("\"{trimmed}\""))
}

/// A provider that turns an object source into a canonical object URI.
///
/// No network request is made; the record contains `uri` and `key`.
pub struct ObjectReferenceProvider;

#[async_trait]
impl LookupProvider for ObjectReferenceProvider {
    fn protocol(&self) -> &'static str {
        "object"
    }

    async fn lookup(
        &self,
        source: &ExternalSource,
        key: &str,
        _limit: usize,
    ) -> Result<Vec<ExternalRecord>> {
        let ExternalSource::Object(source) = source else {
            return Err(Error::Unsupported {
                operation: "object lookup for a non-object source".to_owned(),
            });
        };
        let key = source.key_template.replace("{key}", key.trim_matches('/'));
        let uri = format!(
            "{}/{}",
            source.base.trim_end_matches('/'),
            key.trim_start_matches('/')
        );
        let mut values = BTreeMap::new();
        values.insert("uri".to_owned(), uri);
        values.insert("key".to_owned(), key);
        Ok(vec![ExternalRecord { values }])
    }
}

/// A registry of lookup providers by protocol.
#[derive(Default)]
pub struct ProviderRegistry {
    providers: BTreeMap<String, Arc<dyn LookupProvider>>,
}

impl ProviderRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a provider, replacing one with the same protocol.
    pub fn insert(&mut self, provider: Arc<dyn LookupProvider>) {
        self.providers
            .insert(provider.protocol().to_owned(), provider);
    }

    /// Returns a provider for a protocol.
    #[must_use]
    pub fn get(&self, protocol: &str) -> Option<Arc<dyn LookupProvider>> {
        self.providers.get(protocol).cloned()
    }

    /// Registered protocols.
    #[must_use]
    pub fn protocols(&self) -> Vec<&str> {
        self.providers.keys().map(String::as_str).collect()
    }
}

/// The result of resolving one mapping target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetLookup {
    /// Catalog resource.
    pub resource: Id,
    /// Key sent to the source.
    pub key: String,
    /// Rows returned.
    pub records: Vec<ExternalRecord>,
    /// Fields mapped onto catalog properties.
    pub mapped: BTreeMap<Id, Vec<String>>,
}

/// The result of looking up one mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookupOutcome {
    /// Mapping used.
    pub mapping: Id,
    /// Source protocol.
    pub protocol: String,
    /// One entry per expanded target.
    pub targets: Vec<TargetLookup>,
}

/// Registers mappings and performs dynamic lookups.
pub struct MappingService {
    catalog: Arc<CatalogManager>,
    providers: ProviderRegistry,
}

impl MappingService {
    /// Creates a service over a catalog manager.
    #[must_use]
    pub fn new(catalog: Arc<CatalogManager>) -> Self {
        Self {
            catalog,
            providers: ProviderRegistry::new(),
        }
    }

    /// Registers a lookup provider.
    pub fn register_provider(&mut self, provider: Arc<dyn LookupProvider>) {
        self.providers.insert(provider);
    }

    /// Registered provider protocols.
    #[must_use]
    pub fn protocols(&self) -> Vec<&str> {
        self.providers.protocols()
    }

    /// The catalog manager.
    #[must_use]
    pub fn catalog(&self) -> &Arc<CatalogManager> {
        &self.catalog
    }

    /// Persists a mapping as RDF.
    ///
    /// # Errors
    ///
    /// Propagates storage failures.
    pub fn register(&self, mapping: &ResourceMapping) -> Result<()> {
        let graph = GraphName::Iri(vocab::mapping_graph());
        self.catalog.insert_node(&graph, &mapping.to_node())
    }

    /// Reads one mapping.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when absent.
    pub fn mapping(&self, id: &Id) -> Result<ResourceMapping> {
        self.catalog.entity(id)
    }

    /// Lists registered mappings.
    ///
    /// # Errors
    ///
    /// Propagates storage and decoding failures.
    pub fn mappings(&self) -> Result<Vec<ResourceMapping>> {
        self.catalog.entities(&vocab::RESOURCE_MAPPING)
    }

    /// Looks up every target of a registered mapping.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unsupported`] when no provider serves the source
    /// protocol, and propagates provider failures.
    pub async fn lookup(&self, mapping: &Id) -> Result<LookupOutcome> {
        let mapping = self.mapping(mapping)?;
        let provider = self
            .providers
            .get(mapping.source.protocol())
            .ok_or_else(|| Error::Unsupported {
                operation: format!(
                    "no lookup provider is registered for protocol {:?}",
                    mapping.source.protocol()
                ),
            })?;
        let targets = self.expand(&mapping)?;
        self.lookup_targets(&mapping, provider, targets).await
    }

    async fn lookup_targets(
        &self,
        mapping: &ResourceMapping,
        provider: Arc<dyn LookupProvider>,
        targets: Vec<Id>,
    ) -> Result<LookupOutcome> {
        let mut results = Vec::with_capacity(targets.len());
        for resource in targets {
            self.catalog
                .require_access(&self.catalog.access_request(READ_ACTION, resource.clone()))?;
            let key = self.key_for(&mapping.key, &resource)?;
            let records = provider
                .lookup(&mapping.source, &key, mapping.limit)
                .await?;
            let mut mapped: BTreeMap<Id, Vec<String>> = BTreeMap::new();
            for record in &records {
                for (property, values) in mapping.apply_fields(record) {
                    mapped.entry(property).or_default().extend(values);
                }
            }
            results.push(TargetLookup {
                resource,
                key,
                records,
                mapped,
            });
        }
        Ok(LookupOutcome {
            mapping: mapping.id.clone(),
            protocol: mapping.source.protocol().to_owned(),
            targets: results,
        })
    }

    /// Looks up every mapping that applies to one resource.
    ///
    /// A mapping applies when it targets the resource directly or targets a
    /// collection that contains it.
    ///
    /// # Errors
    ///
    /// Propagates catalog and provider failures.
    pub async fn lookup_resource(&self, resource: &Id) -> Result<Vec<LookupOutcome>> {
        let mut outcomes = Vec::new();
        for mapping in self.mappings()? {
            let applies = match &mapping.target {
                MappingTarget::Resource { resource: target } => target == resource,
                MappingTarget::Collection { collection } => self
                    .catalog
                    .collection_members(collection)?
                    .iter()
                    .any(|member| member == resource),
            };
            if applies {
                let provider = self
                    .providers
                    .get(mapping.source.protocol())
                    .ok_or_else(|| Error::Unsupported {
                        operation: format!(
                            "no lookup provider is registered for protocol {:?}",
                            mapping.source.protocol()
                        ),
                    })?;
                outcomes.push(
                    self.lookup_targets(&mapping, provider, vec![resource.clone()])
                        .await?,
                );
            }
        }
        Ok(outcomes)
    }

    /// Looks up all mappings that target a collection.
    ///
    /// # Errors
    ///
    /// Propagates catalog and provider failures.
    pub async fn lookup_collection(&self, collection: &Id) -> Result<Vec<LookupOutcome>> {
        let mut outcomes = Vec::new();
        for mapping in self.mappings()? {
            if matches!(
                &mapping.target,
                MappingTarget::Collection { collection: target } if target == collection
            ) {
                outcomes.push(self.lookup(&mapping.id).await?);
            }
        }
        Ok(outcomes)
    }

    /// Expands a mapping target into concrete resource IRIs.
    ///
    /// # Errors
    ///
    /// Returns [`Error::NotFound`] when the collection is absent.
    pub fn expand(&self, mapping: &ResourceMapping) -> Result<Vec<Id>> {
        match &mapping.target {
            MappingTarget::Resource { resource } => Ok(vec![resource.clone()]),
            MappingTarget::Collection { collection } => {
                let mut members = self.catalog.collection_members(collection)?;
                let mut seen = BTreeSet::new();
                members.retain(|member| seen.insert(member.clone()));
                Ok(members)
            }
        }
    }

    fn key_for(&self, selector: &KeySelector, resource: &Id) -> Result<String> {
        match selector {
            KeySelector::LocalName => Ok(resource.local_name().to_owned()),
            KeySelector::Constant { value } => Ok(value.clone()),
            KeySelector::Property { property } => {
                let node = self.catalog.node(resource)?;
                let values: Vec<String> = node
                    .properties
                    .iter()
                    .filter(|(predicate, _)| predicate == property)
                    .map(|(_, value)| match value {
                        crate::entity::PropertyValue::Iri { value } => {
                            value.local_name().to_owned()
                        }
                        other => other.as_text(),
                    })
                    .collect();
                values.into_iter().next().ok_or_else(|| {
                    Error::validation(format!(
                        "resource {resource} has no value for key property {property}"
                    ))
                })
            }
        }
    }
}

impl Collection {
    /// Returns the collection's own IRI as a lookup target.
    #[must_use]
    pub fn target(&self) -> MappingTarget {
        MappingTarget::Collection {
            collection: self.id.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_sql_with_quoted_identifiers() {
        let mut source = SqlSource::table("postgres", "prod", "public.customers", "id");
        source.columns = vec!["name".to_owned(), "email".to_owned()];
        assert_eq!(
            build_sql(&source, 25).unwrap(),
            "SELECT \"name\", \"email\" FROM \"public\".\"customers\" WHERE \"id\" = ? LIMIT 25"
        );
        source.key_column = "id; DROP TABLE customers".to_owned();
        assert!(build_sql(&source, 10).is_err());
    }

    #[test]
    fn query_override_requires_a_placeholder() {
        let mut source = SqlSource::table("sqlite", "local", "customers", "id");
        source.query = Some("SELECT * FROM customers".to_owned());
        assert!(build_sql(&source, 10).is_err());
        source.query = Some("SELECT * FROM customers WHERE id = ?".to_owned());
        assert_eq!(
            build_sql(&source, 10).unwrap(),
            "SELECT * FROM customers WHERE id = ? LIMIT 10"
        );
    }
}

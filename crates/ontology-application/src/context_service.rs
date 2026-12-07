//! In-memory contextual execution state (Phase 1: design §§3-4).
//!
//! Holds the mutable environment, call stack, and org reference registries.
//! No LLM surface. `use` changes the environment data point only, never
//! ownership or hierarchy.

use std::collections::BTreeMap;
use std::sync::RwLock;

use ontology_core::command::{ContextCommand, ContextResult};
use ontology_core::context::{
    resolve as resolve_scope, validate_key, ContextFrame, DataPoint, DataValue, Environment,
    FrameLifetime,
};
use ontology_core::error::{Error, Result};
use ontology_core::id::Id;
use ontology_core::org::{Application, ContextualAssociation, ProjectRef, Workspace};

/// Runtime state for the `Context` command family.
pub struct ContextService {
    env: RwLock<Environment>,
    stack: RwLock<Vec<ContextFrame>>,
    workspaces: RwLock<BTreeMap<String, Workspace>>,
    applications: RwLock<BTreeMap<String, Application>>,
    projects: RwLock<BTreeMap<String, ProjectRef>>,
    associations: RwLock<BTreeMap<String, ContextualAssociation>>,
    /// Service-level resolution defaults from `[context]`; lowest
    /// precedence in `Resolve`, under per-request defaults.
    system_defaults: RwLock<Vec<DataPoint>>,
}

impl Default for ContextService {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextService {
    /// Creates empty contextual state.
    #[must_use]
    pub fn new() -> Self {
        Self {
            env: RwLock::new(Environment::new()),
            stack: RwLock::new(Vec::new()),
            workspaces: RwLock::new(BTreeMap::new()),
            applications: RwLock::new(BTreeMap::new()),
            projects: RwLock::new(BTreeMap::new()),
            associations: RwLock::new(BTreeMap::new()),
            system_defaults: RwLock::new(Vec::new()),
        }
    }

    /// Sets service-level resolution defaults from `[context]`.
    ///
    /// Values become literal data points; in `Resolve` they apply at the
    /// lowest precedence, under per-request defaults.
    pub fn set_system_defaults(&self, defaults: &BTreeMap<String, String>) {
        let mut points: Vec<DataPoint> = defaults
            .iter()
            .map(|(key, value)| DataPoint::literal(key.clone(), value.clone()))
            .collect();
        points.sort_by(|left, right| left.key.cmp(&right.key));
        if let Ok(mut guard) = self.system_defaults.write() {
            *guard = points;
        }
    }

    /// Reads the service-level resolution defaults.
    fn snapshot_system_defaults(&self) -> Result<Vec<DataPoint>> {
        self.system_defaults
            .read()
            .map(|guard| guard.clone())
            .map_err(|_| Error::Storage {
                detail: "context defaults lock poisoned".to_owned(),
            })
    }

    /// Dispatches one [`ContextCommand`].
    pub fn execute(&self, command: ContextCommand) -> Result<ContextResult> {
        match command {
            ContextCommand::EnvShow => Ok(ContextResult {
                resolved: None,
                environment: Some(self.snapshot_env()?),
                stack: None,
                message: None,
            }),
            ContextCommand::EnvGet { key } => {
                let env = self.env.read().map_err(|_| Error::Storage {
                    detail: "context environment lock poisoned".to_owned(),
                })?;
                let point = env.get(&key).ok_or_else(|| Error::NotFound {
                    kind: "environment",
                    id: key.clone(),
                })?;
                let mut single = Environment::new();
                single.set(point.clone());
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(single),
                    stack: None,
                    message: None,
                })
            }
            ContextCommand::EnvSet { key, value } => {
                validate_key(&key)?;
                let mut env = self.env.write().map_err(|_| Error::Storage {
                    detail: "context environment lock poisoned".to_owned(),
                })?;
                env.set(DataPoint::literal(key, value));
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(env.clone()),
                    stack: None,
                    message: None,
                })
            }
            ContextCommand::EnvUnset { key } => {
                let mut env = self.env.write().map_err(|_| Error::Storage {
                    detail: "context environment lock poisoned".to_owned(),
                })?;
                if !env.unset(&key) {
                    return Err(Error::NotFound {
                        kind: "environment",
                        id: key,
                    });
                }
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(env.clone()),
                    stack: None,
                    message: None,
                })
            }
            ContextCommand::StackShow => Ok(ContextResult {
                resolved: None,
                environment: None,
                stack: Some(self.snapshot_stack()?),
                message: None,
            }),
            ContextCommand::StackPush {
                name,
                data_points,
                lifetime,
            } => {
                let mut stack = self.stack.write().map_err(|_| Error::Storage {
                    detail: "context stack lock poisoned".to_owned(),
                })?;
                let parent = stack.last().map(|frame| frame.id.clone());
                let frame = ContextFrame::new(
                    name,
                    data_points,
                    lifetime.unwrap_or(FrameLifetime::Ephemeral),
                    parent,
                );
                stack.push(frame);
                Ok(ContextResult {
                    resolved: None,
                    environment: None,
                    stack: Some(stack.clone()),
                    message: None,
                })
            }
            ContextCommand::StackPop => {
                let mut stack = self.stack.write().map_err(|_| Error::Storage {
                    detail: "context stack lock poisoned".to_owned(),
                })?;
                let popped = stack.pop().ok_or_else(|| Error::NotFound {
                    kind: "context_frame",
                    id: "top".to_owned(),
                })?;
                Ok(ContextResult {
                    resolved: None,
                    environment: None,
                    stack: Some(stack.clone()),
                    message: Some(format!("popped {}", popped.name)),
                })
            }
            ContextCommand::StackInspect { index } => {
                let stack = self.stack.read().map_err(|_| Error::Storage {
                    detail: "context stack lock poisoned".to_owned(),
                })?;
                let frame = stack.get(index).ok_or_else(|| Error::NotFound {
                    kind: "context_frame",
                    id: index.to_string(),
                })?;
                Ok(ContextResult {
                    resolved: None,
                    environment: None,
                    stack: Some(vec![frame.clone()]),
                    message: None,
                })
            }
            ContextCommand::Resolve { ops, defaults } => {
                let env = self.snapshot_env()?;
                let stack = self.snapshot_stack()?;
                // Service-level `[context]` defaults apply first (lowest
                // precedence); per-request defaults override them per key.
                let mut merged = self.snapshot_system_defaults()?;
                merged.extend(defaults);
                let resolved = resolve_scope(&env, &stack, &ops, &merged);
                Ok(ContextResult {
                    resolved: Some(resolved),
                    environment: Some(env),
                    stack: Some(stack),
                    message: None,
                })
            }
            ContextCommand::WorkspaceCreate { id, title } => {
                let mut map = self.workspaces.write().map_err(|_| Error::Storage {
                    detail: "context workspace lock poisoned".to_owned(),
                })?;
                if map.contains_key(id.as_str()) {
                    return Err(Error::Conflict {
                        kind: "workspace",
                        id: id.to_string(),
                    });
                }
                let mut ws = Workspace::new(id.clone());
                ws.title = title;
                map.insert(id.to_string(), ws);
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some(format!("workspace {}", id.as_str())),
                })
            }
            ContextCommand::WorkspaceGet { id } => {
                let map = self.workspaces.read().map_err(|_| Error::Storage {
                    detail: "context workspace lock poisoned".to_owned(),
                })?;
                if !map.contains_key(id.as_str()) {
                    return Err(Error::NotFound {
                        kind: "workspace",
                        id: id.to_string(),
                    });
                }
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some(format!("workspace {}", id.as_str())),
                })
            }
            ContextCommand::WorkspaceList => Ok(ContextResult {
                resolved: None,
                environment: Some(self.snapshot_env()?),
                stack: None,
                message: Some(format!(
                    "{} workspace(s)",
                    self.workspaces
                        .read()
                        .map_err(|_| {
                            Error::Storage {
                                detail: "context workspace lock poisoned".to_owned(),
                            }
                        })?
                        .len()
                )),
            }),
            ContextCommand::WorkspaceUse { id } => {
                if !self
                    .workspaces
                    .read()
                    .map_err(|_| Error::Storage {
                        detail: "context workspace lock poisoned".to_owned(),
                    })?
                    .contains_key(id.as_str())
                {
                    return Err(Error::NotFound {
                        kind: "workspace",
                        id: id.to_string(),
                    });
                }
                // `use` changes the environment data point only: never ownership.
                self.set_env_ref("workspace", id.as_str())?;
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some(format!("using workspace {}", id.as_str())),
                })
            }
            ContextCommand::ApplicationCreate { id, title } => {
                let mut map = self.applications.write().map_err(|_| Error::Storage {
                    detail: "context application lock poisoned".to_owned(),
                })?;
                if map.contains_key(id.as_str()) {
                    return Err(Error::Conflict {
                        kind: "application",
                        id: id.to_string(),
                    });
                }
                let mut app = Application::new(id.clone());
                app.title = title;
                map.insert(id.to_string(), app);
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some(format!("application {}", id.as_str())),
                })
            }
            ContextCommand::ApplicationGet { id } => {
                let map = self.applications.read().map_err(|_| Error::Storage {
                    detail: "context application lock poisoned".to_owned(),
                })?;
                if !map.contains_key(id.as_str()) {
                    return Err(Error::NotFound {
                        kind: "application",
                        id: id.to_string(),
                    });
                }
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some(format!("application {}", id.as_str())),
                })
            }
            ContextCommand::ApplicationList => Ok(ContextResult {
                resolved: None,
                environment: Some(self.snapshot_env()?),
                stack: None,
                message: Some(format!(
                    "{} application(s)",
                    self.applications
                        .read()
                        .map_err(|_| {
                            Error::Storage {
                                detail: "context application lock poisoned".to_owned(),
                            }
                        })?
                        .len()
                )),
            }),
            ContextCommand::ApplicationUse { id } => {
                if !self
                    .applications
                    .read()
                    .map_err(|_| Error::Storage {
                        detail: "context application lock poisoned".to_owned(),
                    })?
                    .contains_key(id.as_str())
                {
                    return Err(Error::NotFound {
                        kind: "application",
                        id: id.to_string(),
                    });
                }
                self.set_env_ref("application", id.as_str())?;
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some(format!("using application {}", id.as_str())),
                })
            }
            ContextCommand::ProjectCreate { id } => {
                let mut map = self.projects.write().map_err(|_| Error::Storage {
                    detail: "context project lock poisoned".to_owned(),
                })?;
                if map.contains_key(id.as_str()) {
                    return Err(Error::Conflict {
                        kind: "project",
                        id: id.to_string(),
                    });
                }
                map.insert(id.to_string(), ProjectRef::new(id.clone()));
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some(format!("project {}", id.as_str())),
                })
            }
            ContextCommand::ProjectGet { id } => {
                let map = self.projects.read().map_err(|_| Error::Storage {
                    detail: "context project lock poisoned".to_owned(),
                })?;
                if !map.contains_key(id.as_str()) {
                    return Err(Error::NotFound {
                        kind: "project",
                        id: id.to_string(),
                    });
                }
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some(format!("project {}", id.as_str())),
                })
            }
            ContextCommand::ProjectList => Ok(ContextResult {
                resolved: None,
                environment: Some(self.snapshot_env()?),
                stack: None,
                message: Some(format!(
                    "{} project(s)",
                    self.projects
                        .read()
                        .map_err(|_| {
                            Error::Storage {
                                detail: "context project lock poisoned".to_owned(),
                            }
                        })?
                        .len()
                )),
            }),
            ContextCommand::ProjectUse { id } => {
                if !self
                    .projects
                    .read()
                    .map_err(|_| Error::Storage {
                        detail: "context project lock poisoned".to_owned(),
                    })?
                    .contains_key(id.as_str())
                {
                    return Err(Error::NotFound {
                        kind: "project",
                        id: id.to_string(),
                    });
                }
                self.set_env_ref("project", id.as_str())?;
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some(format!("project {}", id.as_str())),
                })
            }
            ContextCommand::AssociationCreate(association) => {
                association.validate()?;
                let mut map = self.associations.write().map_err(|_| Error::Storage {
                    detail: "context association lock poisoned".to_owned(),
                })?;
                let key = association.id.to_string();
                if map.contains_key(&key) {
                    return Err(Error::Conflict {
                        kind: "contextual_association",
                        id: key,
                    });
                }
                map.insert(key, association);
                Ok(ContextResult {
                    resolved: None,
                    environment: Some(self.snapshot_env()?),
                    stack: None,
                    message: Some("association created".to_owned()),
                })
            }
            ContextCommand::AssociationValidate(association) => {
                association.validate()?;
                Ok(ContextResult {
                    resolved: None,
                    environment: None,
                    stack: None,
                    message: Some("association valid".to_owned()),
                })
            }
        }
    }

    fn snapshot_env(&self) -> Result<Environment> {
        self.env
            .read()
            .map(|env| env.clone())
            .map_err(|_| Error::Storage {
                detail: "context environment lock poisoned".to_owned(),
            })
    }

    fn snapshot_stack(&self) -> Result<Vec<ContextFrame>> {
        self.stack
            .read()
            .map(|stack| stack.clone())
            .map_err(|_| Error::Storage {
                detail: "context stack lock poisoned".to_owned(),
            })
    }

    fn set_env_ref(&self, key: &str, iri: &str) -> Result<()> {
        let id = Id::new(iri)?;
        let mut env = self.env.write().map_err(|_| Error::Storage {
            detail: "context environment lock poisoned".to_owned(),
        })?;
        let mut point = DataPoint::resource(key, id.as_str());
        point.provenance = Some(ontology_core::context::ProvenanceRef {
            layer: "action".to_owned(),
            run: None,
        });
        let _ = DataValue::Resource;
        env.set(point);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ontology_core::command::{Command, ContextCommand};
    use ontology_core::context::{ContextOp, DataValue};

    #[test]
    fn env_set_get_unset() {
        let service = ContextService::new();
        service
            .execute(ContextCommand::EnvSet {
                key: "dataset".to_owned(),
                value: "research".to_owned(),
            })
            .unwrap();
        let result = service
            .execute(ContextCommand::EnvGet {
                key: "dataset".to_owned(),
            })
            .unwrap();
        assert!(result.environment.is_some());
        service
            .execute(ContextCommand::EnvUnset {
                key: "dataset".to_owned(),
            })
            .unwrap();
        assert!(service
            .execute(ContextCommand::EnvGet {
                key: "dataset".to_owned(),
            })
            .is_err());
    }

    #[test]
    fn use_changes_env_only() {
        let service = ContextService::new();
        let id = Id::new("urn:example:proj").unwrap();
        service
            .execute(ContextCommand::ProjectCreate { id: id.clone() })
            .unwrap();
        let result = service
            .execute(ContextCommand::ProjectUse { id: id.clone() })
            .unwrap();
        let env = result.environment.unwrap();
        let point = env.get("project").unwrap();
        assert_eq!(
            point.value,
            DataValue::Resource("urn:example:proj".to_owned())
        );
        // Project registry still holds exactly one entry; nothing hierarchical.
        let result = service.execute(ContextCommand::ProjectList).unwrap();
        assert!(result.message.unwrap().contains('1'));
    }

    #[test]
    fn resolve_merges_independently() {
        let service = ContextService::new();
        service
            .execute(ContextCommand::EnvSet {
                key: "workspace".to_owned(),
                value: "urn:example:ws".to_owned(),
            })
            .unwrap();
        let result = service
            .execute(ContextCommand::Resolve {
                ops: vec![ContextOp::replace(
                    "dataset",
                    DataValue::Resource("urn:example:ds".to_owned()),
                )],
                defaults: Vec::new(),
            })
            .unwrap();
        let resolved = result.resolved.unwrap();
        assert_eq!(resolved.dataset_refs, vec!["urn:example:ds"]);
        assert_eq!(resolved.workspace_refs, vec!["urn:example:ws"]);
    }

    #[test]
    fn context_commands_round_trip() {
        let command = Command::Context(ContextCommand::EnvSet {
            key: "dataset".to_owned(),
            value: "research".to_owned(),
        });
        let value = serde_json::to_value(&command).expect("serialize command");
        assert_eq!(value["family"], "context");
        assert_eq!(value["command"]["action"], "envSet");
        assert_eq!(
            serde_json::from_value::<Command>(value).expect("round trip"),
            command
        );
    }
}

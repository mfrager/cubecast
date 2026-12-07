//! Bounded pagination for list operations (Phase 12: design §38).
//!
//! Every list operation pages: callers ask for a `limit` (default
//! [`DEFAULT_PAGE_LIMIT` = 100) starting at `offset`, and the response
//! echoes the applied values in [`CollectionResult`](crate::command::CollectionResult)
//! so capping is explicit, never silent. Requested limits above
//! `limits.max_page_size` are clamped to the cap; offsets past the end
//! return an empty page.

/// Default page size when the caller names no limit (design §38).
pub const DEFAULT_PAGE_LIMIT: usize = 100;

/// Applied pagination: the window `[offset, offset + limit)` clamped to `total`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pagination {
    /// Page size actually applied (clamped to the cap).
    pub limit: usize,
    /// Rows skipped.
    pub offset: usize,
    /// Total rows available before paging.
    pub total: usize,
}

impl Pagination {
    /// Number of rows in this page.
    #[must_use]
    pub fn count(self) -> usize {
        self.total.saturating_sub(self.offset).min(self.limit)
    }
}

/// Resolves a requested page against the total row count and the configured
/// cap (`limits.max_page_size`).
///
/// - `limit = None` selects [`DEFAULT_PAGE_LIMIT`].
/// - Requested limits above `max_page_size` clamp to the cap (the echoed
///   [`Pagination::limit`] makes the clamp visible to the caller).
/// - `offset = None` starts at zero; offsets past `total` yield an empty page.
///
/// # Errors
///
/// Returns [`Error::Config`](crate::error::Error::Config) when
/// `max_page_size` is zero (rejected by [`Config::validate`](crate::config::Config::validate),
/// so this only fires for hand-built configurations).
pub fn paginate(
    total: usize,
    limit: Option<usize>,
    offset: Option<usize>,
    max_page_size: usize,
) -> crate::error::Result<Pagination> {
    if max_page_size == 0 {
        return Err(crate::error::Error::Config {
            detail: "limits.max_page_size must be greater than zero".to_owned(),
        });
    }
    let offset = offset.unwrap_or(0).min(total);
    let limit = limit
        .unwrap_or(DEFAULT_PAGE_LIMIT)
        .min(max_page_size)
        .max(1);
    Ok(Pagination {
        limit,
        offset,
        total,
    })
}

/// Pages already-materialized JSON rows, returning the window plus the
/// applied [`Pagination`].
#[must_use]
pub fn page_items(
    items: Vec<serde_json::Value>,
    pagination: Pagination,
) -> (Vec<serde_json::Value>, Pagination) {
    let total = items.len();
    let pagination = Pagination {
        total,
        ..pagination
    };
    let end = pagination
        .offset
        .saturating_add(pagination.limit)
        .min(total);
    let window = items[pagination.offset..end].to_vec();
    (window, pagination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_a_hundred_rows() {
        let page = paginate(1000, None, None, 1000).expect("page");
        assert_eq!(page.limit, DEFAULT_PAGE_LIMIT);
        assert_eq!(page.offset, 0);
        assert_eq!(page.count(), DEFAULT_PAGE_LIMIT);
    }

    #[test]
    fn clamps_to_the_configured_cap() {
        let page = paginate(1000, Some(10_000), None, 250).expect("page");
        assert_eq!(page.limit, 250);
    }

    #[test]
    fn offset_past_the_end_is_an_empty_page() {
        let page = paginate(10, None, Some(99), 1000).expect("page");
        assert_eq!(page.offset, 10);
        assert_eq!(page.count(), 0);
        let (window, _) = page_items((0..10).map(|n| serde_json::json!(n)).collect(), page);
        assert!(window.is_empty());
    }

    #[test]
    fn zero_cap_is_rejected() {
        assert!(paginate(10, None, None, 0).is_err());
    }

    #[test]
    fn pages_materialize_the_window() {
        let items: Vec<serde_json::Value> = (0..10).map(|n| serde_json::json!(n)).collect();
        let page = paginate(10, Some(4), Some(6), 1000).expect("page");
        let (window, applied) = page_items(items, page);
        assert_eq!(
            window,
            vec![
                serde_json::json!(6),
                serde_json::json!(7),
                serde_json::json!(8),
                serde_json::json!(9)
            ]
        );
        assert_eq!(applied.count(), 4);
    }
}

use rusqlite::types::Value as SqlValue;
use rusqlite::{Row, params_from_iter};
use serde::Serialize;

use super::{COLUMNS, Db, MediaItem, MediaKind, descendants, lock, row_to_item, sql_err};

const TIMELINE_COLUMNS: &str =
    "id, taken_at, mtime_ns, size_bytes, width, height, kind = 'video', duration_ms";

const SORTED_FOLDER_MAX: usize = 20_000;

/// Query parameters for [`Db::query_media`].
#[derive(Debug, Clone, Default)]
pub struct MediaQuery {
    /// Folder prefix filter; `None` or an empty string matches everything.
    pub folder: Option<String>,
    /// Case-insensitive search term.
    pub q: Option<String>,
    /// Only photos or only videos.
    pub kind: Option<MediaKind>,
    /// Only items starred in Diascope's private cache DB.
    pub starred_only: bool,
    /// Cursor: `taken_at` of the last item of the previous page.
    pub before_taken: Option<i64>,
    /// Cursor: `id` of the last item of the previous page.
    pub before_id: Option<String>,
    /// Maximum number of items to return (`0` means the default of 200).
    pub limit: usize,
}

/// One photo or video in [`Db::timeline`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimelineItem {
    pub id: u64,
    pub taken_at: i64,
    pub mtime_ns: i64,
    pub size_bytes: u64,
    pub width: u32,
    pub height: u32,
    pub is_video: bool,
    pub duration_ms: Option<u32>,
}

impl TimelineItem {
    /// The id under which [`Db::get_by_id`] knows this item.
    pub fn media_id(&self) -> String {
        format!("{:016x}", self.id)
    }
}

/// One page of query results plus the cursor for the next page.
#[derive(Debug, Clone, Serialize)]
pub struct MediaPage {
    /// Items ordered by `taken_at DESC, id DESC`.
    pub items: Vec<MediaItem>,
    /// Whether another page is available.
    pub has_more: bool,
    /// Cursor to pass as `before_taken`, or `None` on the last page.
    pub next_taken: Option<i64>,
    /// Cursor to pass as `before_id`, or `None` on the last page.
    pub next_id: Option<String>,
}

impl Db {
    /// Query the library with cursor pagination.
    pub fn query_media(&self, query: &MediaQuery) -> Result<MediaPage, String> {
        let limit = if query.limit == 0 {
            200
        } else {
            query.limit.min(1000)
        };
        let folder_size = self.size_of_filter(query)?;
        let (sql, values) = media_sql(
            COLUMNS,
            query,
            folder_size,
            limit as i64 + 1,
            self.favorites_key.as_deref(),
        );

        let mut items = {
            let reader = lock(&self.reader)?;
            let mut stmt = reader.prepare_cached(&sql).map_err(sql_err)?;
            let rows = stmt
                .query_map(params_from_iter(values), row_to_item)
                .map_err(sql_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sql_err)?
        };

        let has_more = items.len() > limit;
        items.truncate(limit);
        let (next_taken, next_id) = match items.last() {
            Some(last) if has_more => (Some(last.taken_at), Some(last.id.clone())),
            _ => (None, None),
        };

        Ok(MediaPage {
            items,
            has_more,
            next_taken,
            next_id,
        })
    }

    /// Every matching item, newest first, with just what a grid needs to place
    /// it. `before_taken`, `before_id` and `limit` are ignored.
    pub fn timeline(&self, query: &MediaQuery) -> Result<Vec<TimelineItem>, String> {
        let query = MediaQuery {
            before_taken: None,
            before_id: None,
            ..query.clone()
        };
        let folder_size = self.size_of_filter(&query)?;
        let (sql, values) = media_sql(
            TIMELINE_COLUMNS,
            &query,
            folder_size,
            -1,
            self.favorites_key.as_deref(),
        );
        let reader = lock(&self.reader)?;
        let mut stmt = reader.prepare_cached(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(values), row_to_timeline_item)
            .map_err(sql_err)?;
        rows.collect::<Result<_, _>>().map_err(sql_err)
    }

    fn size_of_filter(&self, query: &MediaQuery) -> Result<usize, String> {
        folder_filter(query).map_or(Ok(0), |folder| self.folder_size(folder))
    }
}

fn row_to_timeline_item(row: &Row<'_>) -> rusqlite::Result<TimelineItem> {
    let id = row.get_ref(0)?.as_str()?;
    let side = |index| -> rusqlite::Result<u32> {
        Ok(u32::try_from(row.get::<_, i64>(index)?).unwrap_or(0))
    };
    Ok(TimelineItem {
        id: u64::from_str_radix(id, 16).unwrap_or(0),
        taken_at: row.get(1)?,
        mtime_ns: row.get(2)?,
        size_bytes: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
        width: side(4)?,
        height: side(5)?,
        is_video: row.get(6)?,
        duration_ms: row
            .get::<_, Option<i64>>(7)?
            .and_then(|value| u32::try_from(value).ok()),
    })
}

fn media_sql(
    columns: &str,
    query: &MediaQuery,
    folder_size: usize,
    limit: i64,
    favorites_key: Option<&str>,
) -> (String, Vec<SqlValue>) {
    let mut index = "media_by_date";
    let mut clauses = Vec::new();
    let mut values: Vec<SqlValue> = Vec::new();
    let mut bind = |value: SqlValue| {
        values.push(value);
        format!("?{}", values.len())
    };

    if let Some(kind) = query.kind {
        index = "media_by_kind";
        clauses.push(format!("kind = {}", bind(kind.as_str().to_owned().into())));
    }

    if query.starred_only {
        match favorites_key {
            Some(key) => {
                let key = bind(key.to_owned().into());
                clauses.push(format!(
                    "id IN (SELECT id FROM fav.favorites WHERE library_key = {key})"
                ));
            }
            None => clauses.push("id IN (SELECT id FROM starred)".to_owned()),
        }
    }

    if let Some(folder) = folder_filter(query) {
        if folder_size <= SORTED_FOLDER_MAX {
            index = "media_by_folder";
        }
        let (first, last) = descendants(folder);
        let folder = bind(folder.to_owned().into());
        let first = bind(first.into());
        let last = bind(last.into());
        clauses.push(format!(
            "folder >= {folder} AND folder < {last} AND (folder = {folder} OR folder >= {first})"
        ));
    }

    if let Some(term) = query.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        let needle = bind(term.to_lowercase().into());
        let matches = [
            "filename",
            "folder",
            "camera_make",
            "camera_model",
            "lens_model",
        ]
        .map(|column| format!("contains_ci({column}, {needle})"));
        clauses.push(format!("({})", matches.join(" OR ")));
    }

    match (query.before_taken, &query.before_id) {
        (Some(taken), Some(id)) => clauses.push(format!(
            "(taken_at, id) < ({}, {})",
            bind(taken.into()),
            bind(id.clone().into())
        )),
        (Some(taken), None) => clauses.push(format!("taken_at < {}", bind(taken.into()))),
        _ => {}
    }

    let limit = bind(limit.into());
    let filter = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let sql = format!(
        "SELECT {columns} FROM media INDEXED BY {index} {filter} \
         ORDER BY taken_at DESC, id DESC LIMIT {limit}"
    );
    (sql, values)
}

fn folder_filter(query: &MediaQuery) -> Option<&str> {
    query.folder.as_deref().filter(|folder| !folder.is_empty())
}

#[cfg(test)]
mod tests {
    use super::super::tests::explain;
    use super::*;

    fn plan(query: &MediaQuery, folder_size: usize) -> String {
        let (sql, values) = media_sql(COLUMNS, query, folder_size, 120, None);
        explain(&sql, params_from_iter(values))
    }

    #[test]
    fn pages_are_read_straight_from_an_index() {
        let page = MediaQuery {
            before_taken: Some(1),
            before_id: Some("f".to_owned()),
            ..MediaQuery::default()
        };
        let folder = |page: &MediaQuery| MediaQuery {
            folder: Some("a".to_owned()),
            ..page.clone()
        };
        let video = |page: &MediaQuery| MediaQuery {
            kind: Some(MediaKind::Video),
            ..page.clone()
        };
        let big = SORTED_FOLDER_MAX + 1;

        for (name, query, folder_size, expected) in [
            (
                "first page",
                MediaQuery::default(),
                0,
                "SCAN media USING INDEX media_by_date",
            ),
            (
                "next page",
                page.clone(),
                0,
                "SEARCH media USING INDEX media_by_date ((taken_at,id)<(?,?))",
            ),
            (
                "kind",
                video(&page),
                0,
                "SEARCH media USING INDEX media_by_kind (kind=? AND (taken_at,id)<(?,?))",
            ),
            (
                "big folder",
                folder(&page),
                big,
                "SEARCH media USING INDEX media_by_date ((taken_at,id)<(?,?))",
            ),
            (
                "kind in a big folder",
                folder(&video(&page)),
                big,
                "SEARCH media USING INDEX media_by_kind (kind=? AND (taken_at,id)<(?,?))",
            ),
            (
                "small folder",
                folder(&page),
                SORTED_FOLDER_MAX,
                "SEARCH media USING INDEX media_by_folder (folder>? AND folder<?); \
                 USE TEMP B-TREE FOR ORDER BY",
            ),
        ] {
            assert_eq!(plan(&query, folder_size), expected, "{name}");
        }
    }
}

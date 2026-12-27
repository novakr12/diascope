use std::collections::HashMap;

use diascope::db::FolderEntry;

use super::format;

const OPEN_LEVELS: usize = 2;

#[derive(Debug, Default)]
pub struct FolderTree {
    folders: Vec<Folder>,
    opened: HashMap<String, bool>,
    rows: Vec<Row>,
}

#[derive(Debug)]
struct Folder {
    path: String,
    name: String,
    count: usize,
    children: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub depth: usize,
    pub path: String,
    pub name: String,
    pub count: String,
    pub has_children: bool,
    pub is_expanded: bool,
}

fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

impl FolderTree {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn replace(&mut self, entries: Vec<FolderEntry>) {
        let total = entries.iter().find(|entry| entry.path.is_empty());
        let mut folders = vec![Folder {
            path: String::new(),
            name: "All Media".to_owned(),
            count: total.map_or(0, |entry| entry.count),
            children: Vec::new(),
        }];
        let entries = entries.into_iter().filter(|entry| !entry.path.is_empty());
        folders.extend(entries.map(|entry| Folder {
            name: format::one_line(&entry.name).into_owned(),
            path: entry.path,
            count: entry.count,
            children: Vec::new(),
        }));

        let positions: HashMap<&str, usize> = folders
            .iter()
            .enumerate()
            .map(|(index, folder)| (folder.path.as_str(), index))
            .collect();
        let parents: Vec<usize> = folders[1..]
            .iter()
            .map(|folder| positions.get(parent_of(&folder.path)).copied().unwrap_or(0))
            .collect();
        for (index, parent) in parents.into_iter().enumerate() {
            folders[parent].children.push(index + 1);
        }
        if folders[0].count == 0 {
            folders[0].count = folders[0]
                .children
                .iter()
                .map(|child| folders[*child].count)
                .sum();
        }
        self.folders = folders;
        self.update_rows();
    }

    pub fn expand_to(&mut self, folder: Option<&str>) {
        let selected = folder.unwrap_or_default();
        let mut path = selected;
        while !path.is_empty() {
            let has_children = self
                .folders
                .iter()
                .any(|folder| folder.path == path && !folder.children.is_empty());
            if has_children {
                self.opened.insert(path.to_owned(), true);
            }
            path = parent_of(path);
        }
        self.opened.insert(String::new(), true);
        self.update_rows();
    }

    pub fn toggle(&mut self, path: &str) {
        if let Some(row) = self.rows.iter().find(|row| row.path == path) {
            self.opened.insert(path.to_owned(), !row.is_expanded);
            self.update_rows();
        }
    }

    fn update_rows(&mut self) {
        let mut rows = Vec::new();
        if !self.folders.is_empty() {
            self.add_rows(0, 0, &mut rows);
        }
        self.rows = rows;
    }

    fn add_rows(&self, index: usize, depth: usize, rows: &mut Vec<Row>) {
        let folder = &self.folders[index];
        let has_children = !folder.children.is_empty();
        let is_open = self
            .opened
            .get(&folder.path)
            .copied()
            .unwrap_or(depth < OPEN_LEVELS);
        rows.push(Row {
            depth,
            path: folder.path.clone(),
            name: folder.name.clone(),
            count: format::count(folder.count),
            has_children,
            is_expanded: has_children && is_open,
        });
        if is_open {
            for child in &folder.children {
                self.add_rows(*child, depth + 1, rows);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree_of(folders: &[(&str, usize)]) -> FolderTree {
        let mut tree = FolderTree::default();
        tree.replace(entries(folders));
        tree
    }

    fn entries(folders: &[(&str, usize)]) -> Vec<FolderEntry> {
        let entry = |(path, count): &(&str, usize)| FolderEntry {
            path: (*path).to_owned(),
            name: path.rsplit('/').next().unwrap_or_default().to_uppercase(),
            count: *count,
        };
        folders.iter().map(entry).collect()
    }

    fn shown(tree: &FolderTree) -> Vec<(usize, &str)> {
        tree.rows()
            .iter()
            .map(|row| (row.depth, row.path.as_str()))
            .collect()
    }

    #[test]
    fn children_nest_under_their_parent_and_two_levels_are_open() {
        let tree = tree_of(&[("", 5), ("a", 2), ("a/b", 1), ("a/b/c", 0)]);
        assert_eq!(shown(&tree), [(0, ""), (1, "a"), (2, "a/b")]);
        let states = tree
            .rows()
            .iter()
            .map(|row| (row.has_children, row.is_expanded));
        assert_eq!(
            states.collect::<Vec<_>>(),
            [(true, true), (true, true), (true, false)]
        );
        assert_eq!(tree.rows()[2].name, "B");
    }

    #[test]
    fn a_folder_between_a_parent_and_its_children_does_not_part_them() {
        let tree = tree_of(&[("a", 3), ("a b", 1), ("a/c", 2)]);
        assert_eq!(shown(&tree), [(0, ""), (1, "a"), (2, "a/c"), (1, "a b")]);
    }

    #[test]
    fn orphans_fall_back_to_the_root() {
        let tree = tree_of(&[("x/y/z", 4), ("plain", 1)]);
        assert_eq!(shown(&tree), [(0, ""), (1, "x/y/z"), (1, "plain")]);
    }

    #[test]
    fn the_root_is_named_all_media_and_counts_everything() {
        let tree = tree_of(&[("", 1234), ("a", 2)]);
        assert_eq!(tree.rows()[0].name, "All Media");
        assert_eq!(tree.rows()[0].count, "1,234");
        assert_eq!(shown(&tree), [(0, ""), (1, "a")]);
    }

    #[test]
    fn without_a_total_the_root_sums_its_direct_children() {
        let tree = tree_of(&[("a", 2), ("a/b", 10), ("c", 3)]);
        assert_eq!(tree.rows()[0].count, "5");
    }

    #[test]
    fn no_folders_leaves_only_the_root() {
        let tree = tree_of(&[]);
        assert_eq!(shown(&tree), [(0, "")]);
        assert_eq!(tree.rows()[0].count, "0");
        assert!(!tree.rows()[0].is_expanded);
        assert!(FolderTree::default().rows().is_empty());
    }

    #[test]
    fn what_was_opened_and_closed_survives_new_counts() {
        let folders = [("a", 9), ("a/b", 9), ("a/b/c", 9), ("d", 1), ("d/e", 1)];
        let mut tree = tree_of(&folders);
        tree.toggle("a/b");
        tree.toggle("d");
        tree.toggle("not there");
        let expected = [(0, ""), (1, "a"), (2, "a/b"), (3, "a/b/c"), (1, "d")];
        assert_eq!(shown(&tree), expected);
        tree.replace(entries(&folders));
        assert_eq!(shown(&tree), expected);
        tree.toggle("");
        assert_eq!(shown(&tree), [(0, "")]);
    }

    #[test]
    fn folders_are_the_same_in_every_app() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/same_everywhere.json")).unwrap();
        for case in cases["folders"].as_array().unwrap() {
            let folders: Vec<(&str, usize)> = case["in"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    let path = entry[0].as_str().unwrap();
                    let count = entry[1].as_u64().unwrap() as usize;
                    (path, count)
                })
                .collect();
            let tree = tree_of(&folders);
            let rows: Vec<(usize, String, String)> = tree
                .rows()
                .iter()
                .map(|row| (row.depth, row.path.clone(), row.count.clone()))
                .collect();
            let wanted: Vec<(usize, String, String)> = case["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| {
                    let depth = row[0].as_u64().unwrap() as usize;
                    let path = row[1].as_str().unwrap().to_owned();
                    let count = format::count(row[2].as_u64().unwrap() as usize);
                    (depth, path, count)
                })
                .collect();
            assert_eq!(rows, wanted);
        }
    }

    #[test]
    fn selecting_a_folder_opens_the_way_to_it() {
        let mut tree = tree_of(&[("a", 9), ("a/b", 9), ("a/b/c", 9), ("a/b/c/d", 9)]);
        tree.toggle("a");
        tree.toggle("");
        tree.expand_to(Some("a/b/c"));
        assert_eq!(
            shown(&tree),
            [(0, ""), (1, "a"), (2, "a/b"), (3, "a/b/c"), (4, "a/b/c/d")]
        );
        tree.toggle("");
        tree.expand_to(None);
        assert_eq!(tree.rows().len(), 5);
    }
}

#![cfg(target_os = "linux")]

mod library_support;
use library_support::*;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use diascope::scanner::kind_for_path;

struct Chaos<'a> {
    rng: Rng,
    root: &'a Path,
    links: bool,
}

impl Chaos<'_> {
    fn folder(&mut self) -> PathBuf {
        let folders = ["", "a", "a/b", "a/b/c", "x", "1.png", "Ünï %_", ".hidden"];
        self.root.join(folders[self.rng.below(8)])
    }

    fn file(&mut self) -> PathBuf {
        let names = [
            "1.png",
            "2.png",
            "3 x.png",
            "4.JPG",
            "5%_.webp",
            ".6.png",
            "7.png.part",
            "8.txt",
        ];
        let name = names[self.rng.below(8)];
        self.folder().join(name)
    }

    fn step(&mut self) {
        let _ = match self.rng.below(if self.links { 12 } else { 10 }) {
            0..=2 => {
                let path = self.file();
                let _ = std::fs::create_dir_all(path.parent().expect("parent"));
                std::fs::write(path, png(self.rng.next() as u32))
            }
            3 => std::fs::remove_file(self.file()),
            4 | 5 => std::fs::rename(self.file(), self.file()),
            6 => std::fs::create_dir_all(self.folder()),
            7 => std::fs::rename(self.folder(), self.folder()),
            8 => match self.folder() {
                folder if folder == self.root => Ok(()),
                folder => std::fs::remove_dir_all(folder),
            },
            9 => std::fs::File::options()
                .append(true)
                .open(self.file())
                .and_then(|mut file| std::io::Write::write_all(&mut file, b"more")),
            _ => self.link(),
        };
    }

    fn link(&mut self) -> std::io::Result<()> {
        let root = self.root;
        let hidden = |path: &Path| {
            let below = path.strip_prefix(root).unwrap_or(path);
            below
                .iter()
                .any(|name| name.to_string_lossy().starts_with('.'))
        };
        let mut target = self.file();
        while kind_for_path(&target).is_none() || hidden(&target) {
            target = self.file();
        }
        std::os::unix::fs::symlink(target, self.file())
    }
}

async fn survive_chaos(seed: u64, links: bool) {
    let sandbox = Sandbox::new();
    sandbox.write("a/b/1.png", png(1));
    sandbox.write("x/2.png", png(2));
    let scanner = watched(&sandbox).await;
    let mut events = scanner.subscribe();
    let mut chaos = Chaos {
        rng: Rng(seed),
        root: &sandbox.root,
        links,
    };

    let mut seen = BTreeSet::new();
    for round in 0..12 {
        for _ in 0..1 + chaos.rng.below(25) {
            chaos.step();
        }
        let expected = fresh_index(&sandbox.root).await;
        seen.insert(expected.len());
        let what = format!("round {round} of seed {seed:#x} is indexed");
        eventually(&what, || index_of(scanner.db()) == expected).await;
    }
    assert!(seen.len() > 3, "the operations did something: {seen:?}");
    if !links {
        assert_eq!(full_scans(&mut events), 0, "changes are applied one by one");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn random_changes_give_the_same_index_as_a_fresh_scan() {
    let runs = [0x1dea, 0xbead, 0xcafe, 0xd00d].map(|seed| survive_chaos(seed, false));
    let [a, b, c, d] = runs;
    tokio::join!(a, b, c, d);
}

#[tokio::test(flavor = "multi_thread")]
async fn random_changes_with_links_give_the_same_index_as_a_fresh_scan() {
    tokio::join!(survive_chaos(0x11, true), survive_chaos(0x5eed, true));
}

//! The sort keys that need more than the entry's own fields: by tag, by the folder an item lies in
//! (its path) and by sync state. Everything here is pure; the values a comparison needs are made
//! ONCE before the sort (a batch read off the UI thread by the folder view) and handed over as one
//! `u32` rank per entry, so a comparison never reads anything.
//!
//! - Tag: the rank is the lowest position, in the user's tag list (Settings), among the tags an
//!   item has; no tag at all is [`NO_RANK`], which sorts last in both directions.
//! - Path: the rank is the place of the item's folder among all the folders present (compared
//!   component by component, digits as numbers), so a comparison is one integer compare.
//! - Sync: no side table, the state is in the entry's attributes ([`sync_rank`]).
//!
//! The per-folder layout file keeps the key in two places ([`SortKey::stored`]) so that a build
//! that does not know the new keys still reads the file: see `rf-app/src/layouts.rs`.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::entry::Entry;
use crate::sort::{SortKey, natural_cmp};

/// "No value": an item without a tag. Sorts after every real rank whatever the direction.
pub const NO_RANK: u32 = u32::MAX;

/// FILE_ATTRIBUTE_PINNED (OneDrive & co.: "always keep on this device").
pub const ATTR_PINNED: u32 = 0x0008_0000;

/// The states of the sync column, in the order a sort by it puts them (ascending): what is only in
/// the cloud first, what is here, what is kept here on purpose last.
pub const SYNC_ONLINE_ONLY: u8 = 0;
pub const SYNC_AVAILABLE: u8 = 1;
pub const SYNC_ALWAYS_HERE: u8 = 2;

/// The sync column's state of an entry: the same three cases the column draws.
pub fn sync_rank(e: &Entry) -> u8 {
    if e.is_cloud_placeholder() {
        SYNC_ONLINE_ONLY
    } else if e.attrs & ATTR_PINNED != 0 {
        SYNC_ALWAYS_HERE
    } else {
        SYNC_AVAILABLE
    }
}

/// The tag rank of an item: the lowest `order_of(tag)` among its tags (the position of the tag in
/// the user's list), [`NO_RANK`] when it has none. A tag the list no longer knows counts as none.
pub fn tag_rank(tags: &[u32], order_of: &dyn Fn(u32) -> Option<u32>) -> u32 {
    tags.iter().filter_map(|&t| order_of(t)).min().unwrap_or(NO_RANK)
}

/// Compares two folder paths component by component (`\` or `/`), each with the file manager's
/// natural order, so `C:\a\z` comes before `C:\a b` although ' ' sorts before '\\' as a character,
/// and a folder comes right before its subfolders.
pub fn path_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.split(['\\', '/']).filter(|c| !c.is_empty());
    let mut bi = b.split(['\\', '/']).filter(|c| !c.is_empty());
    loop {
        match (ai.next(), bi.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let o = natural_cmp(x, y);
                if o != Ordering::Equal {
                    return o;
                }
            }
        }
    }
}

/// One rank per input folder: the position of its folder among the distinct folders in
/// [`path_cmp`] order (equal folders share a rank, the first rank is 0). Costs one sort of the
/// DISTINCT folders, not of the items.
pub fn rank_paths<'a>(folders: impl IntoIterator<Item = &'a str>) -> Vec<u32> {
    // Windows paths ignore case, so spellings that differ only in case are ONE folder: they are
    // compared by `folder_key`. (With path_cmp's byte tie-break alone, another folder could sort
    // between two spellings and split the hits of one folder into two runs.)
    let keys: Vec<String> = folders.into_iter().map(folder_key).collect();
    let mut distinct: Vec<&str> = {
        let mut seen: HashMap<&str, ()> = HashMap::new();
        keys.iter().map(|k| k.as_str()).filter(|k| seen.insert(*k, ()).is_none()).collect()
    };
    distinct.sort_by(|x, y| path_cmp(x, y));
    // (two keys that still compare equal, such as "01" and "1", share a rank)
    let mut rank_of: HashMap<&str, u32> = HashMap::with_capacity(distinct.len());
    let mut next = 0u32;
    for (i, f) in distinct.iter().enumerate() {
        if i > 0 && path_cmp(distinct[i - 1], f) != Ordering::Equal {
            next += 1;
        }
        rank_of.insert(*f, next);
    }
    keys.iter().map(|k| rank_of[k.as_str()]).collect()
}

/// The folder as Windows sees it: components lower-cased and joined with one separator, so that
/// `C:\Users`, `c:\users\` and `C:/Users` are one folder.
fn folder_key(f: &str) -> String {
    let mut out = String::with_capacity(f.len());
    for c in f.split(['\\', '/']).filter(|c| !c.is_empty()) {
        if !out.is_empty() {
            out.push('\\');
        }
        out.push_str(&c.to_lowercase());
    }
    out
}



/// Benchmark-informed selection of the bulk update algorithm.
/// Unmeasured sorting keys and folder sizes retain insertion.
fn should_bulk_merge(
    existing: usize,
    added: usize,
    key: crate::sort::SortKey,
) -> bool {
    use crate::sort::SortKey;

    let threshold = match (key, existing) {
        (SortKey::Name, 0..=1_000) => 512,
        (SortKey::Name, 1_001..=10_000) => 2_500,
        (SortKey::Name, 10_001..=100_000) => 5_000,
        (SortKey::Size, 0..=1_000) => 128,
        (SortKey::Size, 1_001..=100_000) => 256,
        _ => return false,
    };

    added >= threshold
}

/// Select insertion or merging without changing ordering semantics.
pub fn merge_new_indices_adaptive(
    mut sorted: Vec<u32>,
    new_indices: std::ops::Range<usize>,
    key: crate::sort::SortKey,
    compare: impl Fn(u32, u32) -> Ordering,
) -> Vec<u32> {
    if should_bulk_merge(sorted.len(), new_indices.len(), key) {
        return merge_new_indices(sorted, new_indices, compare);
    }

    for j in new_indices {
        let j = j as u32;
        let pos = sorted.partition_point(
            |&x| compare(x, j) == Ordering::Less
        );
        sorted.insert(pos, j);
    }

    sorted
}

/// Insert a batch of new indices into an existing sorted order.
/// Equal keys retain the original lower-bound insertion behavior.
pub fn merge_new_indices(
    mut sorted: Vec<u32>,
    new_indices: std::ops::Range<usize>,
    compare: impl Fn(u32, u32) -> Ordering,
) -> Vec<u32> {
    const BULK_THRESHOLD: usize = 64;

    if new_indices.len() < BULK_THRESHOLD {
        for j in new_indices {
            let j = j as u32;
            let pos = sorted.partition_point(
                |&x| compare(x, j) == Ordering::Less
            );
            sorted.insert(pos, j);
        }
        return sorted;
    }

    let mut added: Vec<u32> =
        new_indices.map(|j| j as u32).collect();

    // Repeated lower-bound insertion places later equal
    // entries before earlier equal entries.
    added.sort_unstable_by(|&a, &b| {
        compare(a, b).then_with(|| b.cmp(&a))
    });

    let mut merged =
        Vec::with_capacity(sorted.len() + added.len());

    let mut i = 0;
    let mut j = 0;

    while i < sorted.len() && j < added.len() {
        if compare(sorted[i], added[j]) == Ordering::Less {
            merged.push(sorted[i]);
            i += 1;
        } else {
            merged.push(added[j]);
            j += 1;
        }
    }

    merged.extend_from_slice(&sorted[i..]);
    merged.extend_from_slice(&added[j..]);

    merged
}

/// The sorted order of a ranked key (Tag, Path) after a few entries changed, without sorting again:
/// the old order with the entries that are gone taken out and the changed or new ones put in by
/// binary search (the watcher case). `fresh` is the new entry list, its first `kept` entries are
/// the old ones that stayed (`remap[old index]` = their new index, `u32::MAX` = gone) and the rest
/// are new or changed ones, whose rank `rank_of_new` gives (a changed file keeps the rank it had).
/// `old_ranks` has one rank per old entry. Uses binary insertion for small updates and sorted merge for bulk updates.
pub fn patch_ranked(
    spec: &crate::sort::SortSpec,
    fresh: &[Entry],
    kept: usize,
    sorted_old: &[u32],
    remap: &[u32],
    old_ranks: &[u32],
    rank_of_new: impl Fn(&Entry) -> u32,
) -> Vec<u32> {
    let mut ranks = vec![NO_RANK; fresh.len()];
    for (old, &new) in remap.iter().enumerate() {
        if new != u32::MAX {
            ranks[new as usize] = old_ranks.get(old).copied().unwrap_or(NO_RANK);
        }
    }
    for j in kept..fresh.len() {
        ranks[j] = rank_of_new(&fresh[j]);
    }
    let v: Vec<u32> = sorted_old.iter().filter_map(|&i| remap.get(i as usize).copied().filter(|&j| j != u32::MAX)).collect();

    merge_new_indices_adaptive(v, kept..fresh.len(), spec.key, |a, b| {
        spec.compare_ranked(
            &fresh[a as usize],
            ranks[a as usize],
            &fresh[b as usize],
            ranks[b as usize],
        )
    })
}

impl SortKey {
    /// Keys beyond the five a column of the file list always had. They are never written to the
    /// Settings file (see `make_layout_default`), and the layout file keeps them apart.
    pub fn is_extra(self) -> bool {
        matches!(self, SortKey::Tag | SortKey::Path | SortKey::Sync)
    }

    /// The key needs one rank per entry made before the sort ([`NO_RANK`], [`rank_paths`]).
    pub fn needs_ranks(self) -> bool {
        matches!(self, SortKey::Tag | SortKey::Path)
    }

    /// How a layout file stores the key: `(key an older build knows, name of the newer key)`. A
    /// newer key is written as `Name` (the order an older build can give) plus its own name, so
    /// the older build still parses the file and just sorts by name.
    pub fn stored(self) -> (SortKey, Option<&'static str>) {
        match self {
            SortKey::Tag => (SortKey::Name, Some("tag")),
            SortKey::Path => (SortKey::Name, Some("path")),
            SortKey::Sync => (SortKey::Name, Some("sync")),
            old => (old, None),
        }
    }

    /// The inverse of [`stored`](Self::stored). A name this build does not know (a layout written
    /// by a later build) leaves the key an older build would have read.
    pub fn from_stored(base: SortKey, extra: Option<&str>) -> SortKey {
        match extra {
            Some("tag") => SortKey::Tag,
            Some("path") => SortKey::Path,
            Some("sync") => SortKey::Sync,
            _ => base,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{EntryKind, attrs};
    use crate::sort::{SortDir, SortSpec};

    fn file(name: &str, a: u32) -> Entry {
        Entry::new(name, EntryKind::File, 1, 1, 1, a)
    }

    #[test]
    fn sync_states_follow_the_columns_three_cases_in_the_stated_order() {
        let online = file("a", attrs::OFFLINE);
        let recall = file("b", attrs::RECALL_ON_DATA_ACCESS);
        let here = file("c", attrs::ARCHIVE);
        let pinned = file("d", attrs::ARCHIVE | ATTR_PINNED);
        // a placeholder that is also pinned is still only online (the column draws the cloud first)
        let both = file("e", attrs::OFFLINE | ATTR_PINNED);
        assert_eq!([&online, &recall, &here, &pinned, &both].map(sync_rank), [0, 0, 1, 2, 0]);
        let es = vec![pinned, here, online, recall];
        let mut idx: Vec<u32> = (0..4).collect();
        SortSpec { key: SortKey::Sync, ..SortSpec::default() }.sort_indices(&es, &mut idx);
        // online-only (a, b by name), available, always here
        assert_eq!(idx, vec![2, 3, 1, 0]);
        SortSpec { key: SortKey::Sync, dir: SortDir::Desc, ..SortSpec::default() }.sort_indices(&es, &mut idx);
        assert_eq!(idx, vec![0, 1, 3, 2]);
    }

    #[test]
    fn a_tag_rank_is_the_lowest_position_in_the_users_list() {
        let order = |t: u32| match t {
            10 => Some(0),
            20 => Some(1),
            30 => Some(2),
            _ => None,
        };
        assert_eq!(tag_rank(&[30, 20], &order), 1);
        assert_eq!(tag_rank(&[20, 10], &order), 0);
        assert_eq!(tag_rank(&[], &order), NO_RANK);
        // a tag that was deleted from the list counts as none
        assert_eq!(tag_rank(&[99], &order), NO_RANK);
        assert_eq!(tag_rank(&[99, 30], &order), 2);
    }

    #[test]
    fn tagged_items_come_first_by_tag_order_then_name_and_untagged_stay_last_both_ways() {
        let es = vec![
            file("untagged-b", 0),  // 0
            file("blue-a", 0),      // 1
            file("red-z", 0),       // 2
            file("red-a", 0),       // 3
            file("untagged-a", 0),  // 4
            Entry::new("a-dir", EntryKind::Dir, 0, 1, 1, 0), // 5, red
        ];
        // positions in the user's list: red 0, blue 1
        let ranks = vec![NO_RANK, 1, 0, 0, NO_RANK, 0];
        let mut idx: Vec<u32> = (0..6).collect();
        let asc = SortSpec { key: SortKey::Tag, ..SortSpec::default() };
        asc.sort_indices_ranked(&es, &ranks, &mut idx);
        // folders first (the default), red by name, blue, then untagged by name
        assert_eq!(idx, vec![5, 3, 2, 1, 4, 0]);
        let desc = SortSpec { dir: SortDir::Desc, ..asc };
        desc.sort_indices_ranked(&es, &ranks, &mut idx);
        // direction flips the tag order and the names, the untagged are STILL last
        assert_eq!(idx, vec![5, 1, 2, 3, 0, 4]);
        // no folder preference: the folder is just a red item
        let mixed = SortSpec { dirs_first: false, ..asc };
        mixed.sort_indices_ranked(&es, &ranks, &mut idx);
        assert_eq!(idx, vec![5, 3, 2, 1, 4, 0]);
    }

    #[test]
    fn a_rank_vector_that_is_too_short_does_not_panic_and_counts_as_none() {
        let es = vec![file("b", 0), file("a", 0), file("c", 0)];
        let mut idx: Vec<u32> = (0..3).collect();
        SortSpec { key: SortKey::Tag, ..SortSpec::default() }.sort_indices_ranked(&es, &[0], &mut idx);
        // entry 0 has rank 0, the others (no rank given) are untagged
        assert_eq!(idx, vec![0, 1, 2]);
    }

    #[test]
    fn folder_paths_compare_component_by_component() {
        assert_eq!(path_cmp(r"C:\a\z", r"C:\a b"), Ordering::Less);
        assert_eq!(path_cmp(r"C:\a", r"C:\a\b"), Ordering::Less);
        assert_eq!(path_cmp(r"C:\d2", r"C:\d10"), Ordering::Less);
        // spellings that differ only in case are different but stay next to each other, both ways round
        assert_ne!(path_cmp(r"C:\A", r"c:\a"), Ordering::Equal);
        assert_eq!(path_cmp(r"C:\A", r"c:\a"), path_cmp(r"c:\a", r"C:\A").reverse());
        assert_eq!(path_cmp(r"C:\x\", r"C:\x"), Ordering::Equal);
        assert_eq!(path_cmp("C:/x/y", r"C:\x\y"), Ordering::Equal);
    }

    #[test]
    fn paths_are_ranked_by_folder_and_equal_folders_share_a_rank() {
        let folders = [r"D:\b", r"C:\z", r"C:\a\sub", r"D:\b", r"C:\a", r"C:\z"];
        // distinct, in order: C: 0, C:\sub 1, C:\z 2, D: 3
        assert_eq!(rank_paths(folders), vec![3, 2, 1, 3, 0, 2]);
        assert!(rank_paths(std::iter::empty::<&str>()).is_empty());
    }

    #[test]
    fn a_sort_by_path_groups_by_folder_then_name() {
        let es = vec![file("b.txt", 0), file("a.txt", 0), file("z.txt", 0), file("a.txt", 0)];
        let folders = [r"C:\two", r"C:\two", r"C:\one", r"C:\one"];
        let ranks = rank_paths(folders);
        let mut idx: Vec<u32> = (0..4).collect();
        let spec = SortSpec { key: SortKey::Path, ..SortSpec::default() };
        spec.sort_indices_ranked(&es, &ranks, &mut idx);
        // one: a.txt(3), z.txt(2); two: a.txt(1), b.txt(0)
        assert_eq!(idx, vec![3, 2, 1, 0]);
        let desc = SortSpec { dir: SortDir::Desc, ..spec };
        desc.sort_indices_ranked(&es, &ranks, &mut idx);
        assert_eq!(idx, vec![0, 1, 2, 3]);
    }

    #[test]
    fn spellings_of_one_folder_that_differ_in_case_share_a_rank_and_stay_one_block() {
        // Windows paths ignore case: a root typed as c:\users and one returned as C:\Users are one folder,
        // and a different folder that sorts between the two spellings must not split them
        let folders = [r"C:\Users\Foo", r"C:\Users\Zed", r"c:\users\foo"];
        assert_eq!(rank_paths(folders), vec![0, 1, 0]);
        let es = vec![file("b.txt", 0), file("a.txt", 0), file("c.txt", 0)];
        let ranks = rank_paths(folders);
        let mut idx: Vec<u32> = (0..3).collect();
        SortSpec { key: SortKey::Path, ..SortSpec::default() }.sort_indices_ranked(&es, &ranks, &mut idx);
        // both hits of the one folder (b.txt, c.txt by name), then the other folder's a.txt
        assert_eq!(idx, vec![0, 2, 1]);
    }

    #[test]
    fn a_sort_by_path_keeps_each_folders_hits_together_with_folders_first_only_inside_a_folder() {
        let dir = |n: &str| Entry::new(n, EntryKind::Dir, 0, 1, 1, 0);
        // x is a directory hit in C:\two, a a file hit in C:\one, y a directory hit in C:\one
        let es = vec![dir("x"), file("a", 0), dir("y"), file("b", 0)];
        let folders = [r"C:\two", r"C:\one", r"C:\one", r"C:\two"];
        let ranks = rank_paths(folders);
        let mut idx: Vec<u32> = (0..4).collect();
        let spec = SortSpec { key: SortKey::Path, ..SortSpec::default() };
        spec.sort_indices_ranked(&es, &ranks, &mut idx);
        // one: y (directory first), a; two: x (directory first), b. Not "all directories, then all files".
        assert_eq!(idx, vec![2, 1, 0, 3]);
        // descending flips the folders and the names but a directory still leads inside its folder
        let desc = SortSpec { dir: SortDir::Desc, ..spec };
        desc.sort_indices_ranked(&es, &ranks, &mut idx);
        assert_eq!(idx, vec![0, 3, 2, 1]);
        // folders not preferred: the folder, then the name alone
        let mixed = SortSpec { dirs_first: false, ..spec };
        mixed.sort_indices_ranked(&es, &ranks, &mut idx);
        assert_eq!(idx, vec![1, 2, 3, 0]);
    }

    #[test]
    fn patching_a_ranked_order_removes_the_gone_and_places_the_new_by_their_rank() {
        // old entries: a(tag 0), b(untagged), c(tag 1), d(untagged); sorted: a c b d
        let old_ranks = vec![0, NO_RANK, 1, NO_RANK];
        let old_sorted = vec![0u32, 2, 1, 3];
        // b is gone and c was changed (it comes back at the end, carrying its rank); e is new.
        // fresh = a, d, e, c; kept = 2 (a, d)
        let fresh = vec![file("a", 0), file("d", 0), file("e", 0), file("c", 0)];
        let remap = vec![0, u32::MAX, u32::MAX, 1];
        let spec = SortSpec { key: SortKey::Tag, ..SortSpec::default() };
        let v = patch_ranked(&spec, &fresh, 2, &old_sorted, &remap, &old_ranks, |e| if &*e.name == "c" { 1 } else { NO_RANK });
        // a (0), c (1), then the untagged by name: d, e
        assert_eq!(v, vec![0, 3, 1, 2]);
        // the result is what a full sort with the same ranks gives
        let ranks = vec![0, NO_RANK, NO_RANK, 1];
        let mut full: Vec<u32> = (0..4).collect();
        spec.sort_indices_ranked(&fresh, &ranks, &mut full);
        assert_eq!(v, full);
    }

    #[test]
    fn the_new_keys_are_stored_as_name_plus_their_own_name_and_read_back() {
        for k in [SortKey::Tag, SortKey::Path, SortKey::Sync] {
            let (base, extra) = k.stored();
            assert_eq!(base, SortKey::Name, "an older build must be able to read {k:?}");
            assert_eq!(SortKey::from_stored(base, extra), k);
            assert!(k.is_extra());
        }
        for k in [SortKey::Name, SortKey::Modified, SortKey::Created, SortKey::Size, SortKey::Type] {
            assert_eq!(k.stored(), (k, None));
            assert_eq!(SortKey::from_stored(k, None), k);
            assert!(!k.is_extra());
        }
        // a name from a later build: the key an older build would have read
        assert_eq!(SortKey::from_stored(SortKey::Size, Some("owner")), SortKey::Size);
        assert!(SortKey::Tag.needs_ranks() && SortKey::Path.needs_ranks());
        assert!(!SortKey::Sync.needs_ranks() && !SortKey::Name.needs_ranks());
    }
}

#[cfg(test)]
mod restexplorer_bulk_merge_tests {
    use super::*;
    use std::time::Instant;

    fn reference(
        mut sorted: Vec<u32>,
        new_indices: std::ops::Range<usize>,
        compare: impl Fn(u32, u32) -> Ordering,
    ) -> Vec<u32> {
        for j in new_indices {
            let j = j as u32;
            let pos = sorted.partition_point(
                |&x| compare(x, j) == Ordering::Less
            );
            sorted.insert(pos, j);
        }
        sorted
    }

    #[test]
    fn exact_order_across_batch_sizes() {
        for n in [0usize, 1, 100, 10_000] {
            for k in [0usize, 1, 63, 64, 65, 512, 5000] {
                // Deliberately generate identical sort values.
                let keys: Vec<u32> = (0..n+k)
                    .map(|i| ((i as u32).wrapping_mul(2654435761)) % 257)
                    .collect();

                for descending in [false, true] {
                    let cmp = |a: u32, b: u32| {
                        let o = keys[a as usize]
                            .cmp(&keys[b as usize]);
                        if descending { o.reverse() } else { o }
                    };

                    let mut old: Vec<u32> =
                        (0..n as u32).collect();

                    old.sort_by(|&a, &b| cmp(a, b));

                    let expected =
                        reference(old.clone(), n..n+k, cmp);

                    let actual =
                        merge_new_indices(old, n..n+k, cmp);

                    assert_eq!(
                        actual, expected,
                        "n={n} k={k} descending={descending}"
                    );
                }
            }
        }

        println!("BULK_MERGE_EXACT_ORDER=PASS");
    }

    #[test]
    fn profile_large_folder_updates() {
        use crate::entry::{Entry, EntryKind};
        use crate::sort::SortSpec;

        let n = 100_000usize;
        let k = 5_000usize;

        let entries: Vec<Entry> = (0..n+k)
            .map(|i| {
                let id = (i as u32)
                    .wrapping_mul(2654435761);

                Entry::new(
                    &format!("file-{id:010}.txt"),
                    EntryKind::File,
                    id as u64,
                    0,
                    0,
                    0,
                )
            })
            .collect();

        let spec = SortSpec::default();

        let cmp = |a: u32, b: u32| {
            spec.compare(
                &entries[a as usize],
                &entries[b as usize],
            )
        };

        let mut old: Vec<u32> =
            (0..n as u32).collect();

        old.sort_by(|&a, &b| cmp(a, b));

        for round in 1..=5 {
            let old_input = old.clone();
            let new_input = old.clone();

            let start = Instant::now();
            let before = reference(old_input, n..n+k, cmp);
            let old_ms = start.elapsed().as_secs_f64() * 1000.0;

            let start = Instant::now();
            let after = merge_new_indices(new_input, n..n+k, cmp);
            let new_ms = start.elapsed().as_secs_f64() * 1000.0;

            assert_eq!(before, after);

            println!(
                "BULK_ROUND={round} EXISTING={n} ADDED={k} OLD_MS={old_ms:.4} NEW_MS={new_ms:.4} SPEEDUP={:.2}x ORDER=PASS",
                old_ms / new_ms.max(0.000001)
            );
        }

        println!("BULK_MERGE_PROFILE=PASS");
    }
}

#[cfg(test)]
mod restexplorer_adaptive_sort_tests {
    use super::*;
    use crate::sort::SortKey;

    #[test]
    fn benchmark_threshold_boundaries() {
        for (key, n, threshold) in [
            (SortKey::Name, 1_000, 512),
            (SortKey::Name, 1_001, 2_500),
            (SortKey::Name, 10_000, 2_500),
            (SortKey::Name, 10_001, 5_000),
            (SortKey::Name, 100_000, 5_000),
            (SortKey::Size, 1_000, 128),
            (SortKey::Size, 1_001, 256),
            (SortKey::Size, 100_000, 256),
        ] {
            assert!(!should_bulk_merge(n, threshold - 1, key));
            assert!(should_bulk_merge(n, threshold, key));
            assert!(should_bulk_merge(n, threshold + 1, key));
        }

        assert!(!should_bulk_merge(100_001, 5_000, SortKey::Name));
        assert!(!should_bulk_merge(100_001, 5_000, SortKey::Size));
        assert!(!should_bulk_merge(10_000, 5_000, SortKey::Tag));
        assert!(!should_bulk_merge(10_000, 5_000, SortKey::Path));

        println!("ADAPTIVE_POLICY_BOUNDARIES=PASS");
    }

    #[test]
    fn adaptive_sort_preserves_exact_order() {
        for n in [0usize, 1_000, 10_000, 100_000] {
            for k in [0usize, 1, 64, 128, 256, 512, 2_500, 5_000] {
                let keys: Vec<u32> = (0..n+k)
                    .map(|i| {
                        (i as u32).wrapping_mul(2654435761) % 257
                    })
                    .collect();

                for key in [SortKey::Name, SortKey::Size, SortKey::Tag] {
                    let cmp = |a: u32, b: u32| {
                        keys[a as usize].cmp(&keys[b as usize])
                    };

                    let mut old: Vec<u32> =
                        (0..n as u32).collect();

                    old.sort_by(|&a, &b| cmp(a, b));

                    let mut expected = old.clone();

                    for j in n..n+k {
                        let j = j as u32;

                        let pos = expected.partition_point(
                            |&x| cmp(x, j) == Ordering::Less
                        );

                        expected.insert(pos, j);
                    }

                    let actual = merge_new_indices_adaptive(
                        old,
                        n..n+k,
                        key,
                        cmp,
                    );

                    assert_eq!(
                        expected, actual,
                        "key={key:?} n={n} k={k}"
                    );
                }
            }
        }

        println!("ADAPTIVE_SORT_EXACT_ORDER=PASS");
    }
}

/// A bounded cache of sort orders, never a cache of live file metadata.
mod restexplorer_verified_cache {
    use crate::entry::Entry;
    use crate::sort::{SortKey, SortSpec};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, OnceLock};

    const MAX_SNAPSHOTS: usize = 2;
    const MIN_ENTRIES: usize = 1024;
    const MAX_ENTRIES: usize = 100_000;

    struct Key {
        shown: Arc<str>,
        dir: bool,
        size: u64,
    }

    struct Snapshot {
        path: PathBuf,
        spec: SortSpec,
        keys: Vec<Key>,
        sorted: Arc<Vec<u32>>,
    }

    fn eligible(entries: &[Entry], spec: SortSpec) -> bool {
        (MIN_ENTRIES..=MAX_ENTRIES).contains(&entries.len())
            && matches!(spec.key, SortKey::Name | SortKey::Size)
    }

    impl Snapshot {
        fn new(
            path: &Path,
            entries: &[Entry],
            spec: SortSpec,
            sorted: Arc<Vec<u32>>,
        ) -> Option<Self> {
            if !eligible(entries, spec)
                || !entries.iter().all(|e| e.shown().is_ascii())
            {
                return None;
            }

            let keys = entries.iter().map(|e| Key {
                shown: e.label.as_ref().unwrap_or(&e.name).clone(),
                dir: e.is_dir(),
                size: e.size,
            }).collect();

            Some(Self {
                path: path.to_path_buf(),
                spec,
                keys,
                sorted,
            })
        }

        fn matches(&self, entries: &[Entry]) -> bool {
            self.keys.len() == entries.len()
                && self.keys.iter().zip(entries).all(|(k, e)| {
                    k.shown.as_ref() == e.shown()
                        && k.dir == e.is_dir()
                        && (self.spec.key != SortKey::Size
                            || k.size == e.size)
                })
        }
    }

    #[derive(Default)]
    struct Cache {
        snapshots: Vec<Snapshot>,
    }

    impl Cache {
        fn lookup(
            &mut self,
            path: &Path,
            entries: &[Entry],
            spec: SortSpec,
        ) -> Option<Arc<Vec<u32>>> {
            if !eligible(entries, spec) {
                return None;
            }

            let i = self.snapshots.iter().position(|s| {
                s.path == path && s.spec == spec
            })?;

            let snapshot = self.snapshots.remove(i);

            if !snapshot.matches(entries) {
                return None;
            }

            let sorted = snapshot.sorted.clone();

            // Most recently used snapshot goes last.
            self.snapshots.push(snapshot);
            Some(sorted)
        }

        fn insert(&mut self, snapshot: Snapshot) {
            self.snapshots.retain(|s| {
                s.path != snapshot.path || s.spec != snapshot.spec
            });

            while self.snapshots.len() >= MAX_SNAPSHOTS {
                self.snapshots.remove(0);
            }

            self.snapshots.push(snapshot);
        }
    }

    fn fresh_order(
        entries: &[Entry],
        spec: SortSpec,
    ) -> Arc<Vec<u32>> {
        let mut sorted: Vec<u32> =
            (0..entries.len() as u32).collect();

        spec.sort_indices(entries, &mut sorted);

        Arc::new(sorted)
    }

    pub(super) fn order(
        path: &Path,
        entries: &[Entry],
        spec: SortSpec,
    ) -> Arc<Vec<u32>> {
        static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

        let cache = CACHE.get_or_init(Default::default);

        if let Some(sorted) = cache.lock()
            .unwrap_or_else(|p| p.into_inner())
            .lookup(path, entries, spec)
        {
            return sorted;
        }

        // Never hold the cache lock during sorting.
        let sorted = fresh_order(entries, spec);

        if let Some(snapshot) =
            Snapshot::new(path, entries, spec, sorted.clone())
        {
            cache.lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(snapshot);
        }

        sorted
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::entry::EntryKind;
        use std::time::Instant;

        fn entries(n: usize) -> Vec<Entry> {
            (0..n).map(|i| {
                let id = (i as u32).wrapping_mul(2654435761);

                Entry::new(
                    &format!("file-{id:010}.txt"),
                    EntryKind::File,
                    id as u64,
                    0, 0, 0,
                )
            }).collect()
        }

        #[test]
        fn verifies_fresh_entries_and_sort_settings() {
            let mut data = entries(2048);
            let path = Path::new("cache-test");
            let spec = SortSpec::default();
            let sorted = fresh_order(&data, spec);

            let mut cache = Cache::default();

            cache.insert(
                Snapshot::new(path, &data, spec, sorted.clone()).unwrap()
            );

            let hit = cache.lookup(path, &data, spec).unwrap();

            assert!(Arc::ptr_eq(&sorted, &hit));

            assert!(cache.lookup(
                Path::new("different-folder"), &data, spec
            ).is_none());

            let size_spec = SortSpec {
                key: SortKey::Size,
                ..spec
            };

            assert!(cache.lookup(path, &data, size_spec).is_none());

            // A changed timestamp does not change the name order.
            data[0].modified_ms += 1;

            assert!(cache.lookup(path, &data, spec).is_some());

            // Different enumeration order cannot reuse old indices.
            data.swap(0, 1);

            assert!(cache.lookup(path, &data, spec).is_none());

            let size_sorted = fresh_order(&data, size_spec);

            cache.insert(
                Snapshot::new(path, &data, size_spec, size_sorted).unwrap()
            );

            data[0].size += 10;

            assert!(cache.lookup(path, &data, size_spec).is_none());

            println!("VERIFIED_CACHE_INVALIDATION=PASS");
        }

        #[test]
        fn cache_is_bounded() {
            let data = entries(2048);
            let spec = SortSpec::default();
            let sorted = fresh_order(&data, spec);
            let mut cache = Cache::default();

            for i in 0..5 {
                let path = PathBuf::from(format!("folder-{i}"));

                cache.insert(
                    Snapshot::new(
                        &path, &data, spec, sorted.clone()
                    ).unwrap()
                );
            }

            assert_eq!(cache.snapshots.len(), MAX_SNAPSHOTS);

            assert!(cache.lookup(
                Path::new("folder-0"), &data, spec
            ).is_none());

            println!("VERIFIED_CACHE_BOUNDS=PASS");
        }

        #[test]
        fn benchmark_verified_cache() {
            for n in [10_000usize, 100_000] {
                let data = entries(n);
                let path = Path::new("benchmark-folder");
                let spec = SortSpec::default();

                let sorted = fresh_order(&data, spec);
                let mut cache = Cache::default();

                cache.insert(
                    Snapshot::new(
                        path, &data, spec, sorted.clone()
                    ).unwrap()
                );

                for round in 1..=5 {
                    let t = Instant::now();
                    let expected = fresh_order(&data, spec);
                    let old_ms = t.elapsed().as_secs_f64() * 1000.0;

                    let t = Instant::now();
                    let actual = cache.lookup(path, &data, spec).unwrap();
                    let new_ms = t.elapsed().as_secs_f64() * 1000.0;

                    assert_eq!(expected.as_slice(), actual.as_slice());

                    println!(
                        "CACHE_ROUND={round} N={n} SORT_MS={old_ms:.5} CACHE_MS={new_ms:.5} SPEEDUP={:.2}x ORDER=PASS",
                        old_ms / new_ms.max(0.000001)
                    );
                }
            }

            println!("VERIFIED_CACHE_PROFILE=PASS");
        }
    }
}

/// Reuses a sort order only after validating fresh enumeration results.
pub fn verified_sort_order(
    path: &std::path::Path,
    entries: &[Entry],
    spec: crate::sort::SortSpec,
) -> std::sync::Arc<Vec<u32>> {
    restexplorer_verified_cache::order(path, entries, spec)
}

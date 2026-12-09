
#[cfg(test)]
mod restexplorer_sort_tuning {
    use super::*;
    use crate::entry::{Entry, EntryKind};
    use crate::sort::{SortSpec, SortKey};
    use std::time::Instant;

    fn original(
        mut sorted: Vec<u32>,
        range: std::ops::Range<usize>,
        cmp: impl Fn(u32, u32) -> Ordering,
    ) -> Vec<u32> {
        for j in range {
            let j = j as u32;
            let pos = sorted.partition_point(
                |&x| cmp(x, j) == Ordering::Less
            );
            sorted.insert(pos, j);
        }
        sorted
    }

    fn median(mut v: Vec<f64>) -> f64 {
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    }

    #[test]
    fn benchmark_crossover() {
        for n in [1000usize, 10000, 100000] {
            for k in [64usize, 128, 256, 512, 1024, 2500, 5000] {
                let entries: Vec<Entry> = (0..n+k)
                    .map(|i| {
                        let id = (i as u32)
                            .wrapping_mul(2654435761);

                        Entry::new(
                            &format!("file-{id:010}.txt"),
                            EntryKind::File,
                            id as u64,
                            0, 0, 0,
                        )
                    })
                    .collect();

                for key in [SortKey::Name, SortKey::Size] {
                    let spec = SortSpec {
                        key,
                        ..SortSpec::default()
                    };

                    let cmp = |a: u32, b: u32| {
                        spec.compare(
                            &entries[a as usize],
                            &entries[b as usize],
                        )
                    };

                    let mut old: Vec<u32> =
                        (0..n as u32).collect();

                    old.sort_by(|&a, &b| cmp(a, b));

                    let mut before = Vec::new();
                    let mut after = Vec::new();

                    for round in 0..7 {
                        let a = old.clone();
                        let b = old.clone();

                        let (expected, actual);

                        if round % 2 == 0 {
                            let t = Instant::now();
                            expected = original(a, n..n+k, cmp);
                            before.push(t.elapsed().as_secs_f64());

                            let t = Instant::now();
                            actual = merge_new_indices(b, n..n+k, cmp);
                            after.push(t.elapsed().as_secs_f64());
                        } else {
                            let t = Instant::now();
                            actual = merge_new_indices(b, n..n+k, cmp);
                            after.push(t.elapsed().as_secs_f64());

                            let t = Instant::now();
                            expected = original(a, n..n+k, cmp);
                            before.push(t.elapsed().as_secs_f64());
                        }

                        assert_eq!(expected, actual);
                    }

                    let a = median(before) * 1000.0;
                    let b = median(after) * 1000.0;

                    println!(
                        "SORT_TUNING KEY={key:?} N={n} K={k} INSERT_MS={a:.5} MERGE_MS={b:.5} SPEEDUP={:.3} WINNER={} ORDER=PASS",
                        a / b.max(0.000001),
                        if b < a { "MERGE" } else { "INSERT" }
                    );
                }
            }
        }

        println!("SORT_TUNING_COMPLETE=PASS");
    }
}

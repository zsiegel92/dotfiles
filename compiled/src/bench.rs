//! Headless timing harness for repository and preview workloads.
use crate::{
    preview::{self, Preview},
    repo::{Repo, Source},
};
use anyhow::Result;
use std::{hint::black_box, path::PathBuf, time::Instant};

fn measure<T>(name: &str, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let started = Instant::now();
    let value = work()?;
    println!("{name}\t{:.3}", started.elapsed().as_secs_f64() * 1000.0);
    Ok(black_box(value))
}

pub fn run(repo: &Repo, args: &[String]) -> Result<()> {
    let range = args.first().map(String::as_str).unwrap_or("HEAD~10..HEAD");
    let comparison = repo.compare(range)?;
    let paths: Vec<PathBuf> = args.iter().skip(1).map(PathBuf::from).collect();
    let branches = measure("branches", || repo.branches())?;
    println!("branch_count\t{}", branches.len());
    let changes = measure("range_paths", || repo.changes(&comparison))?;
    println!("change_count\t{}", changes.len());
    let stats = measure("range_stats", || repo.changes_with_stats(&comparison, true))?;
    let (added, removed) = stats
        .iter()
        .filter_map(|change| change.stats)
        .fold((0, 0), |(a, d), (x, y)| (a + x, d + y));
    println!("range_added\t{added}");
    println!("range_removed\t{removed}");
    let dirty = measure("dirty", || repo.dirty())?;
    println!("dirty_count\t{}", dirty.len());
    let mut highlighter = None;
    measure("diff_previews", || {
        for path in &paths {
            let rows = preview::load(
                &mut highlighter,
                Some(repo),
                &Preview::Diff {
                    path: path.clone(),
                    comparison: comparison.clone(),
                    staged: None,
                },
            )?;
            black_box(preview::render(&rows, false, 100));
        }
        Ok(())
    })?;
    let head = Source::Commit(repo.resolve("HEAD")?);
    measure("file_previews", || {
        for path in &paths {
            let rows = preview::load(
                &mut highlighter,
                Some(repo),
                &Preview::File {
                    path: repo.root.join(path),
                    source: head.clone(),
                    directory: false,
                },
            )?;
            black_box(preview::render(&rows, false, 100));
        }
        Ok(())
    })?;
    Ok(())
}

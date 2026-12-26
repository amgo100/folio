//! TEMP
use folio::{Target, loader::Loader};
use std::{path::Path, time::Instant};
fn main() {
    let dir = std::env::args().nth(1).unwrap();
    let text = std::fs::read_to_string(Path::new(&dir).join("main.fol")).unwrap();
    let mut loader = Loader::new(Path::new(&dir)).unwrap();
    let mut world = loader.world(folio::World::builder()).unwrap();
    let mut w = Vec::new();
    loader.load(&mut world, &mut w).unwrap();
    let name = folio::Name::new("main").unwrap();
    let pages = |w: &folio::World| {
        folio::pages(w, Target::Pdf, Some(&name))
            .unwrap()
            .unwrap()
            .pages
            .len()
    };
    let t = Instant::now();
    let n = pages(&world);
    let full = t.elapsed();
    let ps: Vec<usize> = text
        .match_indices("\n\n")
        .map(|(i, _)| i)
        .filter(|&i| {
            let line = text[..i].rsplit('\n').next().unwrap();
            line.len() > 100 && line.as_bytes()[0].is_ascii_alphabetic()
        })
        .collect();
    for (what, with) in [
        ("letter", "x"),
        (
            "sentence",
            " Energy is conserved when no force acts. Energy is conserved when no force acts on it at all.",
        ),
    ] {
        let mut ms: Vec<f64> = Vec::new();
        for k in 0..60 {
            let at = ps[ps.len() / 10 + k * ps.len() * 8 / 10 / 60];
            world.edit_source("main.fol", at..at, with).unwrap();
            let t = Instant::now();
            pages(&world);
            ms.push(t.elapsed().as_secs_f64() * 1e3);
            world
                .edit_source("main.fol", at..at + with.len(), "")
                .unwrap();
            pages(&world);
        }
        ms.sort_by(f64::total_cmp);
        println!(
            "{what}: p50 {:.1} p95 {:.1} max {:.1} ms",
            ms[30], ms[56], ms[59]
        );
    }
    println!("pages {n} full {:.0} ms", full.as_secs_f64() * 1e3);
}

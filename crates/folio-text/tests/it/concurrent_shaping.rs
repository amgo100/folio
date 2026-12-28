//! Calls of [`Cache::shape_all`] that run at once, as the builds of several
//! variants do (#859): a paragraph another call is shaping is waited for,
//! not shaped again, and a call that stops early leaves nothing for the
//! others to wait for in vain.

use std::sync::mpsc;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use ecow::EcoVec;
use folio_text::{Cache, Lang, Paragraph, Segment, SegmentKind};

/// A paragraph of one segment, without a font.
fn paragraph(text: &str) -> Paragraph {
    Paragraph {
        text: text.into(),
        segments: EcoVec::from([Segment {
            range: 0..text.len(),
            kind: SegmentKind::Text {
                font: None,
                features: EcoVec::new(),
                case: folio_text::Case::AsWritten,
            },
            lang: Lang::new("en"),
            hyphenate: false,
            anchor: false,
        }]),
    }
}

/// Paragraphs that differ, each long enough to take a moment to shape.
fn paragraphs(count: usize) -> Vec<Paragraph> {
    (0..count)
        .map(|i| paragraph(&format!("Paragraph {i}: {}", "word ".repeat(40 + i % 7))))
        .collect()
}

/// Calls that shape the same paragraphs at once get the same results as one
/// call alone, whichever of them shaped each paragraph.
#[test]
fn calls_at_once_get_the_same_results() {
    let paragraphs = Arc::new(paragraphs(300));
    let alone = Cache::new().shape_all(&paragraphs);
    let cache = Arc::new(Cache::new());
    let start = Arc::new(Barrier::new(3));
    let calls: Vec<_> = (0..3)
        .map(|_| {
            let (cache, paragraphs, start) = (cache.clone(), paragraphs.clone(), start.clone());
            thread::spawn(move || {
                start.wait();
                cache.shape_all(&paragraphs)
            })
        })
        .collect();
    for call in calls {
        let shaped = call.join().expect("no call panics");
        assert_eq!(shaped.len(), alone.len());
        for (a, b) in shaped.iter().zip(&alone) {
            assert_eq!(**a, **b);
        }
    }
    assert_eq!(cache.len(), paragraphs.len());
    assert_eq!(cache.shaping(), 0, "no paragraph is left pending");
}

/// A call whose check unwinds, as a cancelled query does, abandons what it
/// had not shaped yet: a call waiting for those paragraphs shapes them
/// itself and finishes.
#[test]
fn a_call_that_stops_leaves_nothing_to_wait_for() {
    let paragraphs = Arc::new(paragraphs(400));
    let cache = Arc::new(Cache::new());
    let (claimed, started) = mpsc::channel();
    let (go_on, release) = mpsc::channel::<()>();
    let first = {
        let (cache, paragraphs) = (cache.clone(), paragraphs.clone());
        thread::spawn(move || {
            let mut told = false;
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                cache.shape_all_checked(&paragraphs, &mut || {
                    // After its first paragraph, the call has entered every
                    // other as pending: let the second call look, then stop.
                    if !told {
                        told = true;
                        claimed.send(()).expect("the test listens");
                        let _ = release.recv_timeout(Duration::from_secs(10));
                        panic!("cancelled");
                    }
                })
            }));
            assert!(result.is_err(), "the first call stops");
        })
    };
    started.recv().expect("the first call starts");
    let second = {
        let (cache, paragraphs) = (cache.clone(), paragraphs.clone());
        thread::spawn(move || cache.shape_all(&paragraphs))
    };
    // Give the second call time to find the first one's pending paragraphs:
    // while the first call holds them, they stay pending.
    thread::sleep(Duration::from_millis(200));
    assert!(cache.shaping() > 0, "the first call holds its paragraphs");
    go_on.send(()).expect("the first call waits");
    first.join().expect("the first call's panic is caught");
    let shaped = second.join().expect("the second call finishes");
    let alone = Cache::new().shape_all(&paragraphs);
    for (a, b) in shaped.iter().zip(&alone) {
        assert_eq!(**a, **b);
    }
    // Every paragraph is shaped, and none is still pending.
    assert_eq!(cache.shaping(), 0);
    assert_eq!(cache.len(), paragraphs.len());
}

/// A call cancelled while it waits for another call's paragraphs unwinds,
/// and leaves the other call to finish them.
#[test]
fn a_waiting_call_can_be_cancelled() {
    let paragraphs = Arc::new(paragraphs(400));
    let cache = Arc::new(Cache::new());
    let (claimed, started) = mpsc::channel();
    let (go_on, release) = mpsc::channel::<()>();
    let first = {
        let (cache, paragraphs) = (cache.clone(), paragraphs.clone());
        thread::spawn(move || {
            let mut told = false;
            cache.shape_all_checked(&paragraphs, &mut || {
                if !told {
                    told = true;
                    claimed.send(()).expect("the test listens");
                    let _ = release.recv_timeout(Duration::from_secs(10));
                }
            })
        })
    };
    started.recv().expect("the first call starts");
    let second = {
        let (cache, paragraphs) = (cache.clone(), paragraphs.clone());
        thread::spawn(move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // Cancelled at its first check, while it waits.
                cache.shape_all_checked(&paragraphs, &mut || panic!("cancelled"))
            }))
            .is_err()
        })
    };
    assert!(
        second.join().expect("the second call returns"),
        "it unwinds"
    );
    go_on.send(()).expect("the first call waits");
    let shaped = first.join().expect("the first call finishes");
    assert_eq!(shaped.len(), paragraphs.len());
    assert_eq!(cache.shaping(), 0);
}

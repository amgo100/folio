//! The media component runs the component conformance suite (SPEC §3.5,
//! §14.2): deterministic builds and calls, a video and a camera on every target with its
//! static fallback, and builds that give the same output after edits and
//! their reverts.

// The compiler's host, shared with `folio-testkit`.
#[path = "../../../folio-testkit/src/conformance.rs"]
#[allow(unreachable_pub)]
mod host;

use folio_component::conformance::{Sample, Suite};
use folio_component::{Scalar, Value};
use folio_component_media::Media;
use host::FolioHost;

use super::cameras::camera;
use super::live::video;

const MANIFEST: &str = r#"
[components]
media = {}

[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en-GB"
styles = ["styles/main.fsty"]

[variants.slides]
targets = ["pdf", "docx", "pptx", "live"]
"#;

const LESSON: &str = r#"#doc(title: [Falling bodies])

#slide[
  = On the Moon

  #video("https://youtu.be/aqz-KE-bpKQ", alt: "A feather and a hammer", from: 5s, to: 20s)
]

#slide[
  = On the bench

  #camera(device: "document camera", alt: "The same with a coin", crop: true)
]
"#;

#[test]
fn media_passes_the_conformance_suite() {
    let text = |t: &str| Value::Str(t.into());
    let seconds = |v: f64| Value::Duration(Scalar::new(v));
    Suite::new(Media::new)
        .instance(video(&[
            ("url", text("https://vimeo.com/76979871/0123abcdef")),
            ("alt", text("A ball in free fall")),
            ("poster", text("poster.svg")),
            ("from", seconds(65.0)),
            ("to", seconds(90.0)),
        ]))
        .instance(video(&[("url", text("not an address"))]))
        .instance(camera(&[
            ("device", text("document camera")),
            ("mirror", Value::Bool(true)),
        ]))
        .sample(
            Sample::new("lesson", MANIFEST)
                .file("styles/main.fsty", "video image { border-radius: 8pt; }\n")
                .file("main.fol", LESSON),
        )
        .run(&mut FolioHost::new())
        .assert_passed();
}

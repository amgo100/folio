//! The leak check and links (SPEC §6.4, §11.1): a link's address is
//! content of its element, so the address of a link the variant shows is
//! text it shows, and that of a link it hides is hidden.

use folio::leaks::{LEAK, LEAK_TEXT};
use folio::{Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n\
                        styles = [\"paper.fsty\"]\n\n\
                        [variants.exam]\ntargets = [\"pdf\"]\n\n\
                        [variants.markscheme]\ntargets = [\"pdf\"]\n";

const STYLE: &str = "figure.answer { display: none; }\n\
                     @variant markscheme { figure.answer { display: block; } }\n";

const ADDRESS: &str = "https://example.org/physics/past-papers/2019/paper-2-mark-scheme";

fn leaks(main: &str) -> Vec<String> {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("paper.fsty", STYLE).unwrap();
    world.set_source("main.fol", main).unwrap();
    let exam = Name::new("exam").unwrap();
    folio::check_leaks(&world, Target::Pdf, Some(&exam), None)
        .unwrap()
        .iter()
        .filter(|d| [LEAK, LEAK_TEXT].contains(&d.code.as_deref().unwrap_or("")))
        .map(|d| d.message.to_string())
        .collect()
}

#[test]
fn a_shown_links_address_is_shown_text() {
    // The exam links to the address under other words; the hidden answer
    // names it too. The address in the PDF is the shown link's.
    let main = format!(
        "#doc(title: [Forces])\n\nRevise with #link(\"{ADDRESS}\")[last year's paper].\n\n\
         #figure(class: \"answer\")[See {ADDRESS}.]\n"
    );
    assert_eq!(leaks(&main), Vec::<String>::new());
}

#[test]
fn a_hidden_links_address_does_not_reach_the_pdf() {
    let main = format!(
        "#doc(title: [Forces])\n\nA ball falls.\n\n\
         #figure(class: \"answer\")[#link(\"{ADDRESS}\")[The worked answer].]\n"
    );
    assert_eq!(leaks(&main), Vec::<String>::new());
    // Written into the exam's metadata, it is a leak.
    let main = format!(
        "#doc(title: [Forces], subject: \"{ADDRESS}\")\n\nA ball falls.\n\n\
         #figure(class: \"answer\")[#link(\"{ADDRESS}\")[The worked answer].]\n"
    );
    assert!(!leaks(&main).is_empty());
}

#[test]
fn a_shown_links_text_is_shown_text() {
    let main = format!(
        "#doc(title: [Forces])\n\nRevise with #link(\"{ADDRESS}\")[the worked answers to last year's second paper].\n\n\
         #figure(class: \"answer\")[As in the worked answers to last year's second paper.]\n"
    );
    assert_eq!(leaks(&main), Vec::<String>::new());
}

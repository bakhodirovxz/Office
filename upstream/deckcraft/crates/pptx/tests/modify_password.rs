//! The password to modify (`p:modifyVerifier`) survives a save and reopen (deckcraft/0953).

use std::io::{Cursor, Read};

#[test]
fn the_password_to_modify_survives_a_save() {
    let mut s = deckcraft_engine::Session::new();
    deckcraft_engine::sample::open_sample(&mut s).unwrap();
    let mut p = s.doc().unwrap().doc.as_ref().clone();
    p.modify_verifier = [("algorithmName", "SHA-512"), ("hashValue", "aGFzaA=="), ("saltValue", "c2FsdA=="), ("spinValue", "100000")]
        .map(|(k, v)| (k.into(), v.into()))
        .into();
    let bytes = deckcraft_pptx::export(&p).unwrap();
    let mut xml = String::new();
    zip::ZipArchive::new(Cursor::new(&bytes)).unwrap().by_name("ppt/presentation.xml").unwrap().read_to_string(&mut xml).unwrap();
    let element = r#"<p:modifyVerifier algorithmName="SHA-512" hashValue="aGFzaA==" saltValue="c2FsdA==" spinValue="100000"/>"#;
    let at = xml.find(element).unwrap_or_else(|| panic!("{xml}"));
    // Schema order: after defaultTextStyle, before extLst.
    assert!(xml.find("</p:defaultTextStyle>").is_some_and(|i| i < at) && xml.find("<p:extLst>").is_none_or(|i| i > at));
    assert_eq!(deckcraft_pptx::import(&bytes).unwrap().modify_verifier, p.modify_verifier);
}

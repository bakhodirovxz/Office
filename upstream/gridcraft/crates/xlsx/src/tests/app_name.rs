// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! The saved package names the product the build was branded with (`OFFICE_PRODUCT_NAME`), not the engine.

use std::io::Read;

use gridcraft_model::Workbook;

use crate::write_xlsx;

#[test]
fn app_xml_names_the_branded_product() {
    let bytes = write_xlsx(&Workbook::default()).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut app = String::new();
    archive.by_name("docProps/app.xml").unwrap().read_to_string(&mut app).unwrap();
    let want = option_env!("OFFICE_PRODUCT_NAME").unwrap_or("GridCraft");
    assert!(app.contains(&format!("<Application>{want}</Application>")), "{app}");
}

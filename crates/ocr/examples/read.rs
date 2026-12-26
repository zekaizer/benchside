//! Reads PNG files with the models in a folder, and times it:
//! `read FOLDER any|korean|latin [--json] PNG...`

use std::path::Path;
use std::time::Instant;

use ocr::{Models, Page, Script, rows, text};
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().ok_or("name the folder of the models")?;
    let script = match arguments.next().as_deref() {
        Some("korean") => Script::Korean,
        Some("latin") => Script::Latin,
        _ => Script::Any,
    };
    let models = Models::open(Path::new(&folder), script)?;
    let (options, files): (Vec<_>, Vec<_>) = arguments.partition(|a| a == "--json");
    let mut pictures = Vec::new();
    for file in &files {
        let picture = image::open(file)?.to_rgb8();
        let begun = Instant::now();
        let mut page = Page::default();
        page.look(&models, picture, &[])?;
        let took = begun.elapsed().as_secs_f64() * 1000.0;
        eprintln!("{file}: {} texts in {took:.0} ms", page.pieces().len());
        let lines = page.pieces().iter().map(|p| {
            let a = p.area;
            json!({"box": [a.x, a.y, a.width, a.height], "text": p.text(), "least": p.confidence})
        });
        pictures.push(json!({"picture": file, "all_ms": took, "lines": lines.collect::<Vec<_>>()}));
        if options.is_empty() {
            for row in rows(page.pieces()) {
                println!("{}", text(&row));
            }
        }
    }
    if !options.is_empty() {
        println!("{}", json!({"pictures": pictures}));
    }
    Ok(())
}

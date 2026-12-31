//! The DOCX conversion entry point, used only in the preview helper process.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

pub(crate) const FLAG: &str = "--docx-to-pdf";

pub(crate) fn run(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let (Some(input), Some(output), None) = (args.next(), args.next(), args.next()) else {
        return ExitCode::from(2);
    };
    match convert(Path::new(&input), Path::new(&output)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("DOCX preview: {err}");
            ExitCode::FAILURE
        }
    }
}

fn convert(input: &Path, output: &Path) -> anyhow::Result<()> {
    let mut doc = wordcraft_docx::read(&std::fs::read(input)?)?;
    doc.ensure_nonempty();
    let fonts: Vec<_> = wordcraft_docx::embedded_fonts(&doc)
        .into_iter()
        .filter_map(|font| {
            wordcraft_fonts::decode_font_file(&font.data)
                .ok()
                .map(|data| (data, font.name))
        })
        .collect();
    if !fonts.is_empty() {
        wordcraft_fonts::FontDb::global().add_document_fonts(fonts);
    }
    let pdf = wordcraft_pdf::export(&doc, &wordcraft_pdf::PdfOptions::default())?;
    Ok(std::fs::write(output, pdf)?)
}

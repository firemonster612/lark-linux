use std::fs::{self, File};
use std::io::Write;
use std::process::Command;

fn helper() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lark"));
    cmd.arg("--docx-to-pdf")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY");
    cmd
}

#[test]
fn docx_helper_requires_two_paths() {
    for args in [
        &[][..],
        &["input.docx"][..],
        &["input.docx", "output.pdf", "extra"][..],
    ] {
        assert_eq!(helper().args(args).status().unwrap().code(), Some(2));
    }
}

#[test]
fn docx_helper_writes_a_pdf_with_pages() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("preview sample.docx");
    let pdf = dir.path().join("preview sample.pdf");
    let mut docx = zip::ZipWriter::new(File::create(&input).unwrap());
    for (name, xml) in [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
                <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
                <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
            </Types>"#,
        ),
        (
            "_rels/.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
            </Relationships>"#,
        ),
        (
            "word/document.xml",
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                <w:body><w:p><w:r><w:t>Preview sample</w:t></w:r></w:p></w:body>
            </w:document>"#,
        ),
    ] {
        docx.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        docx.write_all(xml.as_bytes()).unwrap();
    }
    docx.finish().unwrap();

    assert!(helper().arg(&input).arg(&pdf).status().unwrap().success());
    assert!(fs::read(&pdf).unwrap().starts_with(b"%PDF-"));
    let info = Command::new("pdfinfo").arg(&pdf).output().unwrap();
    assert!(info.status.success());
    let pages = String::from_utf8_lossy(&info.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("Pages:")?.trim().parse::<usize>().ok());
    assert!(pages.is_some_and(|pages| pages > 0));
}

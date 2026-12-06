//! Quick start: the README shows this program, and CI builds and runs it.

use laravel_rust_pdf::{Orientation, Pdf};

fn main() -> Result<(), laravel_rust_pdf::PdfError> {
    let mut pdf = Pdf::load_html("<h1>Quarterly Report</h1><p>Summary paragraph.</p>");
    pdf.set_paper("a4", Orientation::Portrait)
        .add_info("Title", "Quarterly Report")?;

    let bytes = pdf.output()?;
    println!("rendered {} bytes of PDF 1.7", bytes.len());
    Ok(())
}

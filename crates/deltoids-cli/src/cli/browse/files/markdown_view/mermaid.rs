//! A Mermaid diagram drawn in box characters, through merman's terminal
//! renderer. Without the `mermaid` feature every diagram fails, and the
//! view shows its source as code.

/// A drawn diagram: its rows, and how many columns the widest one takes.
#[cfg_attr(not(feature = "mermaid"), allow(dead_code))]
pub(super) struct Diagram {
    pub(super) rows: Vec<String>,
    pub(super) width: usize,
}

/// `source` drawn to fit `width` columns where merman can; a diagram that
/// cannot fit comes back wider. Errors name why it could not be drawn.
#[cfg(feature = "mermaid")]
pub(super) fn diagram(source: &str, width: usize) -> Result<Diagram, String> {
    use merman::ascii::{AsciiViewportPolicy, OverflowPolicy};
    use merman::{AsciiRequest, RenderOutput, RenderRequest, RenderTarget, Renderer};

    let request = AsciiRequest {
        viewport: AsciiViewportPolicy::with_max_width(width.max(1)).overflow(OverflowPolicy::Allow),
        ..AsciiRequest::default()
    };
    let request = RenderRequest::new(source, RenderTarget::Ascii(request), Default::default());
    match Renderer::new().render(request) {
        Ok(RenderOutput::Ascii(Some(output))) => Ok(Diagram {
            width: output.emitted_extent.width,
            rows: output
                .text
                .lines()
                .map(|row| row.trim_end().to_string())
                .collect(),
        }),
        Ok(_) => Err("no diagram found".to_string()),
        Err(error) => Err(error.to_string().lines().next().unwrap_or("").to_string()),
    }
}

#[cfg(not(feature = "mermaid"))]
pub(super) fn diagram(_source: &str, _width: usize) -> Result<Diagram, String> {
    Err("this build has no Mermaid support".to_string())
}

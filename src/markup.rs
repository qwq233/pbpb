use crate::api::{App, Error, Result};

pub async fn convert(app: &App, filename: &str, bytes: Vec<u8>) -> Result<String> {
    let _permit = app
        .conversions
        .acquire()
        .await
        .expect("conversion semaphore");
    let md = filename.ends_with(".md") || filename.ends_with(".markdown");
    tokio::task::spawn_blocking(move || {
        let text = String::from_utf8(bytes).map_err(|_| Error::bad("invalid UTF-8"))?;
        let raw = if md {
            let mut opts = comrak::Options::default();
            opts.extension.table = true;
            opts.extension.strikethrough = true;
            opts.extension.tasklist = true;
            opts.extension.autolink = true;
            opts.extension.footnotes = true;
            comrak::markdown_to_html(&text, &opts)
        } else {
            let tree =
                rst_parser::parse(&text).map_err(|_| Error::bad("invalid reStructuredText"))?;
            let mut out = Vec::new();
            rst_renderer::render_html(&tree, &mut out, false)
                .map_err(|_| Error::bad("invalid reStructuredText"))?;
            String::from_utf8(out).map_err(|_| Error::bad("invalid UTF-8"))?
        };
        Ok(ammonia::clean(&raw))
    })
    .await
    .map_err(|_| Error::bad("conversion failed"))?
}

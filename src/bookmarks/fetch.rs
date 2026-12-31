//! Called on a worker only after an explicit bookmark request.
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
    net::IpAddr,
    sync::{LazyLock, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
    codecs::jpeg::JpegEncoder,
};
use resvg::{tiny_skia, usvg};
use scraper::{Html, Selector};
use ureq::{
    Agent, Body,
    http::{Response, Uri, header::LOCATION},
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};
use url::Url;

use crate::{
    images,
    model::{BookmarkImage, BookmarkMetadata},
};

const HTML_BYTES: u64 = 256 * 1024;
const ICON_BYTES: u64 = 1024 * 1024;
const PHOTO_BYTES: u64 = 5 * 1024 * 1024;
const STORED_BYTES: usize = 512 * 1024;
type Get<'a> = dyn FnMut(&Url) -> Result<Response<Body>> + 'a;

pub(super) fn fetch(url: &Url) -> Result<BookmarkMetadata> {
    // Check each hop ourselves. A fresh agent never carries state between bookmarks.
    let config = Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .proxy(None)
        .user_agent(concat!("Parchment/", env!("CARGO_PKG_VERSION")))
        .build();
    let agent = Agent::with_parts(
        config,
        DefaultConnector::default(),
        BookmarkResolver {
            original: Some(url.origin()),
            addresses: OnceLock::new(),
        },
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    metadata(url, &mut |target| {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .context("Bookmark request timed out")?;
        Ok(agent
            .get(target.as_str())
            .config()
            .timeout_global(Some(remaining.min(Duration::from_secs(5))))
            .build()
            .call()?)
    })
}

/// Permit a local site the user specifically chose, but never let a remote page
/// direct icon requests or redirects to other services on the local network.
/// Check the very addresses passed to the connector, without a second DNS lookup.
#[derive(Debug)]
struct BookmarkResolver {
    original: Option<url::Origin>,
    addresses: OnceLock<ResolvedSocketAddrs>,
}

impl Resolver for BookmarkResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let original = self.original.as_ref().is_some_and(|origin| {
            Url::parse(&uri.to_string()).is_ok_and(|url| url.origin() == *origin)
        });
        // Pin the initial answer for this job so even a same-origin redirect
        // cannot change a public destination into a local one by rebinding DNS.
        if original && let Some(addrs) = self.addresses.get() {
            return Ok(addrs.clone());
        }
        let addrs = DefaultResolver::default().resolve(uri, config, timeout)?;
        if original {
            return Ok(self.addresses.get_or_init(|| addrs).clone());
        }
        if addrs.iter().any(|addr| !public_address(addr.ip())) {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(addrs)
    }
}

fn public_address(address: IpAddr) -> bool {
    match address.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!(ip.octets(), [192, 0, 0, _] | [192, 88, 99, _])
                && !matches!(a, 0 | 224..=255)
                && !matches!((a, b), (100, 64..=127) | (198, 18..=19))
        }
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            (0x2000..0x4000).contains(&first)
                && !matches!(
                    (first, second),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}

/// Filter literal targets before connecting. The resolver checks *all*
/// actual DNS answers as well. A public web read has no local-site exception.
pub(crate) fn public_web_url(url: &Url) -> bool {
    allowed(url)
        && url.as_str().len() <= 8192
        && match url.host() {
            Some(url::Host::Ipv4(ip)) => public_address(ip.into()),
            Some(url::Host::Ipv6(ip)) => public_address(ip.into()),
            Some(url::Host::Domain(name)) => {
                let name = name.trim_end_matches('.');
                name.contains('.')
                    && ![
                        ".local",
                        ".localhost",
                        ".internal",
                        ".home.arpa",
                        ".localdomain",
                    ]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
            }
            None => false,
        }
}

/// One approved chat action permits exactly one request. Unlike a bookmark,
/// it must never follow a redirect or fetch referenced images automatically.
pub(crate) fn public_web_request(url: &Url) -> Result<Response<Body>> {
    ensure!(
        public_web_url(url),
        "Choose a public HTTP or HTTPS URL without credentials"
    );
    let config = Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(12)))
        .proxy(None)
        .user_agent(concat!("Parchment/", env!("CARGO_PKG_VERSION")))
        .build();
    let agent = Agent::with_parts(
        config,
        DefaultConnector::default(),
        BookmarkResolver {
            original: None,
            addresses: OnceLock::new(),
        },
    );
    Ok(agent.get(url.as_str()).call()?)
}

fn allowed(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none()
}

fn resolve(base: &Url, href: &str) -> Option<Url> {
    let href = href.trim();
    if href.is_empty() || href.len() > 8192 || href.starts_with('#') {
        return None;
    }
    let mut target = base.join(href).ok()?;
    target.set_fragment(None);
    (allowed(&target) && !(base.scheme() == "https" && target.scheme() == "http")).then_some(target)
}

fn request(mut url: Url, get: &mut Get<'_>) -> Result<(Url, Body)> {
    ensure!(
        allowed(&url),
        "Choose an HTTP or HTTPS URL without credentials"
    );
    url.set_fragment(None);
    for _ in 0..5 {
        let response = get(&url)?;
        let status = response.status();
        if status.is_success() {
            return Ok((url, response.into_body()));
        }
        ensure!(
            matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308),
            "The site returned {status}."
        );
        url = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|location| resolve(&url, location))
            .context("Invalid or unsafe bookmark redirect")?;
    }
    anyhow::bail!("Too many bookmark redirects")
}

fn read_prefix(mut body: Body, limit: u64) -> Result<Vec<u8>> {
    // Bound the wire data and the decoded data separately, including gzip.
    let mut bytes = Vec::new();
    body.with_config()
        .limit(limit * 2)
        .reader()
        .take(limit)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[derive(Default)]
struct Head {
    details: BookmarkMetadata,
    icons: Vec<Url>,
    photos: Vec<(Url, Option<String>)>,
}

fn metadata(url: &Url, get: &mut Get<'_>) -> Result<BookmarkMetadata> {
    let (page, body) = request(url.clone(), get)?;
    let Head {
        mut details,
        mut icons,
        photos,
    } = if body.mime_type().is_none_or(|mime| {
        mime.eq_ignore_ascii_case("text/html") || mime.eq_ignore_ascii_case("application/xhtml+xml")
    }) {
        let bytes = read_prefix(body, HTML_BYTES)?;
        parse_head(&page, &String::from_utf8_lossy(&bytes))
    } else {
        Head::default()
    };
    // Redirects, <base>, canonical links and og:url must never change what opens.
    details.url = url.as_str().to_owned();
    // Spend the shared deadline on the main card image before optional icons.
    details.image = photos.into_iter().find_map(|(photo, alt)| {
        let (_, body) = request(photo, get).ok()?;
        if body.content_length().is_some_and(|size| size > PHOTO_BYTES) {
            return None;
        }
        let bytes = read_prefix(body, PHOTO_BYTES + 1).ok()?;
        let data = thumbnail(&bytes)?;
        Some(BookmarkImage {
            data: data.into(),
            alt,
        })
    });
    let fallback = page.join("/favicon.ico")?;
    if !icons.contains(&fallback) {
        icons.push(fallback);
    }
    details.icon = icons.into_iter().find_map(|icon| {
        let (_, body) = request(icon, get).ok()?;
        let bytes = read_prefix(body, ICON_BYTES + 1).ok()?;
        let decoded = decode_icon(&bytes)?;
        images::icon_key(decoded).ok()
    });
    ensure!(
        details.title.is_some()
            || details.description.is_some()
            || details.site_name.is_some()
            || details.icon.is_some()
            || details.image.is_some(),
        "No preview details found"
    );
    Ok(details)
}

fn clean_text(text: &str, max: usize) -> Option<String> {
    let text: String = text
        .split_whitespace()
        .take(max)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect();
    (!text.is_empty()).then_some(text)
}

// Open Graph structured properties (secure_url, alt) apply to the preceding
// image. Keep the two URLs together even when the first one is unusable.
#[derive(Default)]
struct Photo<'a> {
    url: Option<&'a str>,
    secure: Option<&'a str>,
    alt: Option<&'a str>,
}

fn photo_tag<'a>(photos: &mut Vec<Photo<'a>>, key: &str, value: &'a str) {
    if photos.is_empty()
        || photos.last().is_some_and(|p| match key {
            "image" | "image:url" | "image:src" => p.url.is_some_and(|url| url != value),
            "image:secure_url" => p.secure.is_some_and(|url| url != value),
            _ => false,
        })
    {
        if photos.len() >= 24 {
            return;
        }
        photos.push(Photo::default());
    }
    let photo = photos.last_mut().unwrap();
    match key {
        "image" | "image:url" | "image:src" => photo.url = Some(value),
        "image:secure_url" => photo.secure = Some(value),
        "image:alt" => photo.alt = Some(value),
        _ => {}
    }
}

fn parse_head(page: &Url, html: &str) -> Head {
    static META: LazyLock<Selector> = LazyLock::new(|| {
        Selector::parse("head > title, head > base[href], head > meta[content], head > link[href]")
            .unwrap()
    });
    let document = Html::parse_document(html);
    let mut head = Head::default();
    let (mut title, mut base) = (None, None);
    let mut fields = BTreeMap::new();
    let (mut og, mut twitter, mut html_photos) = (Vec::new(), Vec::new(), Vec::new());
    let mut links = Vec::new();
    for element in document.select(&META) {
        match element.value().name() {
            "title" if title.is_none() => {
                title = clean_text(&element.text().collect::<String>(), 256)
            }
            "meta" => {
                let value = element.attr("content").unwrap_or("").trim();
                if value.is_empty() {
                    continue;
                }
                let key = ["property", "name", "itemprop"]
                    .into_iter()
                    .filter_map(|name| element.attr(name))
                    .map(str::trim)
                    .find(|name| !name.is_empty())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if let Some(kind) = key.strip_prefix("og:").filter(|v| v.starts_with("image")) {
                    photo_tag(&mut og, kind, value);
                } else if let Some(kind) = key
                    .strip_prefix("twitter:")
                    .filter(|v| v.starts_with("image"))
                {
                    photo_tag(&mut twitter, kind, value);
                } else if key == "image" {
                    photo_tag(&mut html_photos, "image", value);
                } else {
                    fields.entry(key).or_insert(value);
                }
            }
            "base" if base.is_none() => {
                base = element.attr("href").and_then(|href| resolve(page, href))
            }
            "link" => {
                let Some(href) = element.attr("href") else {
                    continue;
                };
                for name in element.attr("rel").unwrap_or("").split_ascii_whitespace() {
                    match name.to_ascii_lowercase().as_str() {
                        "image_src" => photo_tag(&mut html_photos, "image", href),
                        "icon" if links.len() < 24 => links.push((0, href)),
                        "apple-touch-icon" | "apple-touch-icon-precomposed" if links.len() < 24 => {
                            links.push((1, href))
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    let text = |keys: &[&str], max| {
        keys.iter()
            .find_map(|&key| fields.get(key).and_then(|value| clean_text(value, max)))
    };
    head.details.title = text(&["og:title", "twitter:title"], 256)
        .or(title)
        .or_else(|| text(&["title", "name"], 256));
    head.details.description = text(
        &["og:description", "twitter:description", "description"],
        512,
    );
    head.details.site_name = text(
        &[
            "og:site_name",
            "twitter:site",
            "application-name",
            "apple-mobile-web-app-title",
        ],
        120,
    );

    let base = base.as_ref().unwrap_or(page);
    links.sort_by_key(|&(rank, _)| rank);
    for (_, href) in links {
        if let Some(url) = resolve(base, href)
            && !head.icons.contains(&url)
        {
            head.icons.push(url);
            if head.icons.len() == 3 {
                break;
            }
        }
    }
    for photo in og.into_iter().chain(twitter).chain(html_photos) {
        for href in [photo.secure, photo.url].into_iter().flatten() {
            if let Some(url) = resolve(base, href)
                && !head.photos.iter().any(|(other, _)| other == &url)
            {
                head.photos
                    .push((url, photo.alt.and_then(|alt| clean_text(alt, 256))));
                if head.photos.len() == 3 {
                    return head;
                }
            }
        }
    }
    head
}

/// Store only an oriented, metadata-free thumbnail. Opaque photos use JPEG
/// while transparent artwork keeps its alpha channel in a PNG.
fn thumbnail(bytes: &[u8]) -> Option<String> {
    const DECODE_BYTES: u64 = 64 * 1024 * 1024;
    if bytes.len() > PHOTO_BYTES as usize {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format(),
        Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif)
    ) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > 16_000_000 || decoder.total_bytes() > DECODE_BYTES {
        return None;
    }
    use image::metadata::Orientation;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // Downsize before a quarter turn so rotating a large photo never needs
    // a second full-resolution buffer.
    let (max_width, max_height) = match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (512, 768),
        _ => (768, 512),
    };
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    if width > max_width || height > max_height {
        image = image.thumbnail(max_width, max_height);
    }
    image.apply_orientation(orientation);
    for retry in [false, true] {
        if retry {
            image = image.thumbnail(384, 256);
        }
        let rgba = image.to_rgba8();
        let mut output = Cursor::new(Vec::new());
        if rgba.pixels().any(|pixel| pixel[3] < 255) {
            rgba.write_to(&mut output, ImageFormat::Png).ok()?;
        } else {
            JpegEncoder::new_with_quality(&mut output, 84)
                .encode_image(&image.to_rgb8())
                .ok()?;
        }
        if output.get_ref().len() <= STORED_BYTES {
            return Some(STANDARD.encode(output.into_inner()));
        }
    }
    None
}

fn decode_icon(bytes: &[u8]) -> Option<DynamicImage> {
    if bytes.len() > ICON_BYTES as usize {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if reader.format().is_none() {
        return render_svg(bytes);
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

fn render_svg(bytes: &[u8]) -> Option<DynamicImage> {
    // Accept small standalone vector icons. Reject document types, recursive
    // references and expensive effects, and disable all image loading.
    if bytes.len() > 128 * 1024 {
        return None;
    }
    let xml = usvg::roxmltree::Document::parse_with_options(
        std::str::from_utf8(bytes).ok()?,
        usvg::roxmltree::ParsingOptions {
            nodes_limit: 2048,
            ..Default::default()
        },
    )
    .ok()?;
    if xml.root_element().tag_name().name() != "svg"
        || xml.descendants().any(|node| {
            matches!(
                node.tag_name().name(),
                "use" | "filter" | "pattern" | "image"
            ) || node.ancestors().take(48).count() == 48
        })
    {
        return None;
    }
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_xmltree(&xml, &options).ok()?;
    let size = tree.size();
    let scale = 128.0 / size.width().max(size.height());
    let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(
        (128.0 - size.width() * scale) * 0.5,
        (128.0 - size.height() * scale) * 0.5,
    );
    let mut pixmap = tiny_skia::Pixmap::new(128, 128)?;
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    if pixmap.pixels().iter().all(|pixel| pixel.alpha() == 0) {
        return None;
    }
    RgbaImage::from_raw(128, 128, pixmap.take_demultiplied()).map(DynamicImage::ImageRgba8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(data: impl Into<Vec<u8>>) -> Response<Body> {
        Response::new(Body::builder().data(data))
    }

    #[test]
    fn follows_redirect_and_document_base_without_changing_the_saved_url() -> Result<()> {
        let original = Url::parse("https://example.org/go#note")?;
        let preview = metadata(&original, &mut |url| {
            Ok(match url.as_str() {
                "https://example.org/go" => Response::builder()
                    .status(302)
                    .header(LOCATION, "https://example.com/blog/posts/index")
                    .body(Body::builder().data(""))?,
                "https://example.com/blog/posts/index" => reply(
                    r#"<head>
                        <script>let bogus = '<title>decoy</title>';</script>
                        <base href="../images/"/>
                        <meta name="twitter:title" content="Twitter fallback">
                        <meta property="og:title" content="One &amp; Two &#x2014; café">
                        <meta property="OG:DESCRIPTION" content=" The   real &amp; original  ">
                        <meta property="og:site_name" content="Bistro">
                        <meta property="og:url" content="https://wrong.example/">
                        <meta property="og:image" content="http://example.org/insecure">
                        <meta property="og:image:secure_url" content="menu.png">
                        <meta property="og:image:alt" content="Soup &amp; salad">
                        <TITLE>HTML fallback</TITLE>
                        <link HREF="site.svg?a=1&amp;b=2" REL="Shortcut ICON">
                       </head>"#,
                ),
                "https://example.com/blog/images/menu.png" => reply(
                    include_bytes!("../../assets/icons/256x256/ing.ovenl.parchment.png").as_slice(),
                ),
                "https://example.com/blog/images/site.svg?a=1&b=2" => reply(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10"><rect width="20" height="10" fill="red"/></svg>"#,
                ),
                other => panic!("Unexpected URL {other}"),
            })
        })?;
        assert_eq!(preview.url, original.as_str());
        assert_eq!(preview.title.as_deref(), Some("One & Two — café"));
        assert_eq!(preview.description.as_deref(), Some("The real & original"));
        assert_eq!(preview.site_name.as_deref(), Some("Bistro"));
        let photo = preview.image.unwrap();
        assert_eq!(photo.alt.as_deref(), Some("Soup & salad"));
        let data = STANDARD.decode(photo.data.as_bytes())?;
        assert!(data.len() <= STORED_BYTES);
        image::load_from_memory(&data)?;
        let image = images::custom_icon(preview.icon.as_deref().unwrap()).unwrap();
        assert_eq!(image.size, [128, 128]);
        Ok(())
    }

    #[test]
    fn alternate_image_uses_its_own_alt_and_twitter_metadata_beats_html() -> Result<()> {
        let page = Url::parse("https://example.org/news")?;
        let preview = metadata(&page, &mut |url| {
            Ok(match url.path() {
                "/news" => reply(
                    r#"<title>HTML title</title>
                    <meta name="description" content="HTML description">
                    <meta name="twitter:title" content="A story">
                    <meta name="twitter:description" content="Card description">
                    <meta name="twitter:site" content="@Stories">
                    <meta name="twitter:image:src" content="/alternate.png">
                    <meta name="twitter:image:alt" content="Second image">
                    <meta property="og:image:url" content="/failed.jpg">
                    <meta property="og:image:alt" content="First image">
                    <meta property="og:image" content="/oversized">"#,
                ),
                "/favicon.ico" | "/failed.jpg" => reply("not an image"),
                "/oversized" => Response::new(
                    Body::builder()
                        .limit(PHOTO_BYTES + 1)
                        .reader(std::io::repeat(0)),
                ),
                "/alternate.png" => reply(
                    include_bytes!("../../assets/icons/256x256/ing.ovenl.parchment.png").as_slice(),
                ),
                other => panic!("Unexpected path {other}"),
            })
        })?;
        assert_eq!(preview.title.as_deref(), Some("A story"));
        assert_eq!(preview.description.as_deref(), Some("Card description"));
        assert_eq!(preview.site_name.as_deref(), Some("@Stories"));
        assert_eq!(preview.image.unwrap().alt.as_deref(), Some("Second image"));
        assert!(preview.icon.is_none());
        Ok(())
    }

    #[test]
    fn html_metadata_and_icon_survive_a_failed_photo() -> Result<()> {
        let page = Url::parse("https://example.org/")?;
        let preview = metadata(&page, &mut |url| {
            Ok(match url.path() {
                "/" => reply(
                    r#"<title>HTML &amp; title</title>
                    <meta name="description" content="HTML description">
                    <meta name="application-name" content="The app">
                    <meta property="og:image" content="file:///tmp/ignored">
                    <link rel="image_src" href="/broken.png">"#,
                ),
                "/broken.png" => anyhow::bail!("Could not download image"),
                "/favicon.ico" => reply(
                    include_bytes!("../../assets/icons/256x256/ing.ovenl.parchment.png").as_slice(),
                ),
                other => panic!("Unexpected path {other}"),
            })
        })?;
        assert_eq!(preview.title.as_deref(), Some("HTML & title"));
        assert_eq!(preview.description.as_deref(), Some("HTML description"));
        assert_eq!(preview.site_name.as_deref(), Some("The app"));
        assert!(preview.icon.is_some());
        assert!(preview.image.is_none());
        Ok(())
    }

    #[test]
    fn thumbnails_preserve_transparency_aspect_ratio_and_exif_orientation() -> Result<()> {
        use image::ImageEncoder;
        let mut png = Cursor::new(Vec::new());
        RgbaImage::from_pixel(1536, 768, image::Rgba([20, 60, 120, 160]))
            .write_to(&mut png, ImageFormat::Png)?;
        let stored = STANDARD.decode(thumbnail(png.get_ref()).unwrap())?;
        assert_eq!(image::guess_format(&stored)?, ImageFormat::Png);
        let small = image::load_from_memory(&stored)?.into_rgba8();
        assert_eq!(small.dimensions(), (768, 384));
        assert_eq!(small.get_pixel(0, 0)[3], 160);

        let mut jpeg = Vec::new();
        let mut encoder = JpegEncoder::new(&mut jpeg);
        // A minimal little-endian TIFF directory with EXIF orientation 6 (90°).
        encoder.set_exif_metadata(vec![
            73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ])?;
        encoder.encode_image(&image::RgbImage::new(120, 60))?;
        let stored = STANDARD.decode(thumbnail(&jpeg).unwrap())?;
        assert_eq!(image::guess_format(&stored)?, ImageFormat::Jpeg);
        assert_eq!(
            image::load_from_memory(&stored)?.into_rgb8().dimensions(),
            (60, 120)
        );
        Ok(())
    }

    #[test]
    fn missing_title_or_icon_still_yields_a_partial_preview() -> Result<()> {
        let url = Url::parse("https://example.org/news/article")?;
        let title = metadata(&url, &mut |target| match target.path() {
            "/news/article" => Ok(reply(
                r#"<meta property="og:title" content="Tips &amp; tricks">"#,
            )),
            "/favicon.ico" => anyhow::bail!("Missing icon"),
            other => panic!("Unexpected path {other}"),
        })?;
        assert_eq!(title.title.as_deref(), Some("Tips & tricks"));
        assert!(title.icon.is_none());

        let icon = metadata(&url, &mut |target| {
            Ok(match target.path() {
                "/news/article" => reply(r#"<link rel="icon" href="/broken.png">"#),
                "/broken.png" => reply("not an image"),
                "/favicon.ico" => reply(
                    include_bytes!("../../assets/icons/256x256/ing.ovenl.parchment.png").as_slice(),
                ),
                other => panic!("Unexpected path {other}"),
            })
        })?;
        assert!(icon.title.is_none());
        assert!(icon.icon.is_some());
        Ok(())
    }

    #[test]
    fn rejects_unsafe_link_targets_and_limits_untrusted_data() -> Result<()> {
        let secure = Url::parse("https://example.org/")?;
        for href in [
            "file:///etc/passwd",
            "data:text/plain,hello",
            "https://me:pass@site.test",
            "http://example.org/",
        ] {
            assert!(resolve(&secure, href).is_none());
        }
        for ip in [
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.1",
            "::ffff:192.168.1.2",
            "fe80::1",
            "::1",
        ] {
            assert!(!public_address(ip.parse()?));
        }
        let mut count = 0;
        let result = metadata(&secure, &mut |_| {
            count += 1;
            Ok(Response::builder()
                .status(308)
                .header(LOCATION, "/loop")
                .body(Body::builder().data(""))?)
        });
        assert!(result.is_err());
        assert_eq!(count, 5);
        let oversized = Body::builder().reader(std::io::repeat(b'x'));
        assert_eq!(read_prefix(oversized, 256)?.len(), 256);
        let external =
            br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="file:///etc/passwd"/></svg>"#;
        assert!(decode_icon(external).is_none());
        Ok(())
    }
}

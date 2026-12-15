use crate::{generation::Concept, news::Article};
use ab_glyph::FontArc;
use anyhow::{Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{imageops, DynamicImage, Rgb, RgbImage};
use imageproc::drawing::{draw_filled_rect_mut, draw_text_mut, text_size};
use imageproc::rect::Rect;
use reqwest::Client;
use serde_json::{json, Value};
use std::{env, fs, path::Path, time::Duration};

const WIDTH: u32 = 1080;
const HEIGHT: u32 = 1350;
const ART_WIDTH: u32 = 984;
const ART_HEIGHT: u32 = 580;

async fn cloudflare(client: &Client, scene: &str) -> Result<DynamicImage> {
    let account = env::var("CF_ACCOUNT_ID")?;
    anyhow::ensure!(
        account.chars().all(|c| c.is_ascii_hexdigit()),
        "invalid Cloudflare account"
    );
    let token = env::var("CF_API_TOKEN")?;
    let model = env::var("CF_IMAGE_MODEL")
        .unwrap_or_else(|_| "@cf/black-forest-labs/flux-1-schnell".into());
    let response = client.post(format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai/run/{model}"))
        .timeout(Duration::from_secs(18)).bearer_auth(token)
        .json(&json!({"prompt":format!("{scene}. Wide professional editorial comic, centered composition, no written text or logos."),"steps":4}))
        .send().await.map_err(|_| anyhow::anyhow!("Cloudflare network error"))?;
    anyhow::ensure!(
        response.status().is_success(),
        "Cloudflare HTTP {}",
        response.status()
    );
    let data: Value = response.json().await?;
    let bytes = STANDARD.decode(data["result"]["image"].as_str().context("missing image")?)?;
    anyhow::ensure!(bytes.len() <= 10_000_000, "image too large");
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    reader.limits(limits);
    Ok(reader.decode()?)
}

fn local_art() -> RgbImage {
    RgbImage::from_fn(ART_WIDTH, ART_HEIGHT, |x, y| {
        let distance = x.abs_diff(ART_WIDTH / 2) + y.abs_diff(ART_HEIGHT / 2);
        let glow = (500_u32.saturating_sub(distance) / 8) as u8;
        let grid = if x % 96 < 2 || y % 96 < 2 { 12 } else { 0 };
        Rgb([15 + glow / 2 + grid, 32 + glow + grid, 52 + glow + grid])
    })
}

fn load_font() -> Result<FontArc> {
    let bytes = match env::var("POSTER_FONT") {
        Ok(path) => fs::read(path).context("read configured poster font")?,
        Err(_) => include_bytes!("../assets/DejaVuSans-Bold.ttf").to_vec(),
    };
    FontArc::try_from_vec(bytes).context("decode poster font")
}

const INK: Rgb<u8> = Rgb([17, 28, 53]);
const CREAM: Rgb<u8> = Rgb([255, 245, 224]);
const ACCENT: Rgb<u8> = Rgb([255, 206, 116]);

struct Block<'a> {
    text: &'a str,
    bounds: Rect,
    font_sizes: std::ops::RangeInclusive<u32>,
    color: Rgb<u8>,
    centered: bool,
}

fn text_block(image: &mut RgbImage, font: &FontArc, block: Block<'_>) -> Result<()> {
    for size in block.font_sizes.rev() {
        let scale = size as f32;
        let step = size + size / 5;
        let mut lines: Vec<String> = Vec::new();
        let mut line = String::new();
        for word in block.text.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if text_size(scale, font, &candidate).0 <= block.bounds.width() {
                line = candidate;
            } else {
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                line.push_str(word);
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        if lines.is_empty()
            || lines.len() as u32 * step > block.bounds.height()
            || lines
                .iter()
                .any(|line| text_size(scale, font, line).0 > block.bounds.width())
        {
            continue;
        }
        for (index, line) in lines.iter().enumerate() {
            let width = text_size(scale, font, line).0;
            let inset = if block.centered {
                (block.bounds.width() - width) / 2
            } else {
                0
            };
            draw_text_mut(
                image,
                block.color,
                block.bounds.left() + inset as i32,
                block.bounds.top() + (index as u32 * step) as i32,
                scale,
                font,
                line,
            );
        }
        return Ok(());
    }
    anyhow::bail!("poster text exceeds its mobile layout region")
}

pub async fn render(
    client: &Client,
    article: &Article,
    concept: &Concept,
    path: &Path,
) -> Result<&'static str> {
    let art = if env::var("IMAGE_PROVIDER").as_deref() == Ok("local") {
        None
    } else {
        cloudflare(client, &concept.scene).await.ok()
    };
    let provider = if art.is_some() { "cloudflare" } else { "local" };
    render_poster(article, concept, art.as_ref(), path)?;
    Ok(provider)
}

/// Compose the same poster for generated illustrations, local art, and previews.
pub fn render_poster(
    article: &Article,
    concept: &Concept,
    illustration: Option<&DynamicImage>,
    path: &Path,
) -> Result<()> {
    anyhow::ensure!(concept.fits_brief(), "invalid poster content");
    let mut image = RgbImage::from_pixel(WIDTH, HEIGHT, INK);
    let art = illustration.map_or_else(local_art, |source| {
        source
            .resize_to_fill(ART_WIDTH, ART_HEIGHT, imageops::FilterType::Lanczos3)
            .to_rgb8()
    });
    imageops::replace(&mut image, &art, 48, 369);
    draw_filled_rect_mut(&mut image, Rect::at(48, 1062).of_size(984, 219), CREAM);

    let font = load_font()?;
    let date = format!(
        "NEWS UPDATE  •  {}",
        article.published_at.format("%d %b %Y")
    )
    .to_uppercase();
    let source = format!("Source: {}", article.publisher);
    for block in [
        Block {
            text: &date,
            bounds: Rect::at(48, 29).of_size(984, 49),
            font_sizes: 25..=33,
            color: ACCENT,
            centered: true,
        },
        Block {
            text: &concept.headline,
            bounds: Rect::at(48, 86).of_size(984, 146),
            font_sizes: 40..=60,
            color: CREAM,
            centered: true,
        },
        Block {
            text: &concept.context,
            bounds: Rect::at(48, 240).of_size(984, 116),
            font_sizes: 28..=39,
            color: CREAM,
            centered: true,
        },
        Block {
            text: &concept.punchline,
            bounds: Rect::at(48, 966).of_size(984, 90),
            font_sizes: 31..=49,
            color: CREAM,
            centered: true,
        },
        Block {
            text: &concept.facts[0],
            bounds: Rect::at(80, 1082).of_size(920, 92),
            font_sizes: 27..=34,
            color: INK,
            centered: false,
        },
        Block {
            text: &concept.facts[1],
            bounds: Rect::at(80, 1181).of_size(920, 92),
            font_sizes: 27..=34,
            color: INK,
            centered: false,
        },
        Block {
            text: &source,
            bounds: Rect::at(48, 1296).of_size(984, 43),
            font_sizes: 25..=32,
            color: CREAM,
            centered: true,
        },
    ] {
        text_block(&mut image, &font, block)?;
    }
    let file = fs::File::create(path)?;
    image::codecs::jpeg::JpegEncoder::new_with_quality(file, 94).encode_image(&image)?;
    anyhow::ensure!(
        image::image_dimensions(path)? == (WIDTH, HEIGHT),
        "invalid rendered dimensions"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_writes_a_decodable_portrait_jpeg_with_wrapped_text() -> Result<()> {
        let output = tempfile::tempdir()?;
        let path = output.path().join("image.jpg");
        let article = Article {
            title: "Context fixture".into(),
            link: "https://example.org/news".into(),
            publisher: "example.org".into(),
            summary: "Announcement fixture".into(),
            published_at: chrono::Utc::now(),
            score: 8.0,
            corroborated: true,
        };
        let concept = Concept {
            scene: "Two fictional engineers in a lab".into(),
            headline: "The new desktop assistant can now work across apps on your computer".into(),
            context: "Speak or type instructions and the assistant navigates across several desktop apps while you watch.".into(),
            punchline: "The prototype worked on one desk, just as the keynote promised.".into(),
            facts: ["Controls: You can interrupt the assistant or end the session at any point.".into(),
                "Availability: The desktop rollout is currently limited to eligible accounts on supported devices.".into()],
        };
        render_poster(&article, &concept, None, &path)?;
        assert_eq!(image::open(path)?.to_rgb8().dimensions(), (1080, 1350));
        Ok(())
    }

    #[test]
    fn empty_or_excessive_news_details_fail_validation() {
        let concept = Concept {
            scene: "A fictional engineer and cursor".into(),
            headline: "New launch".into(),
            context: "A".repeat(166),
            punchline: "So it begins.".into(),
            facts: ["".into(), "Another fact.".into()],
        };
        assert!(!concept.fits_brief());
    }
}

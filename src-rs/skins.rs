//! Public skin lookups. No account credentials are needed or accepted here.
use base64::{engine::general_purpose::STANDARD, Engine};
use image::Pixel;
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::time::Duration;

const INVALID: &str = "Некорректный ответ сервиса скинов.";
const UNAVAILABLE: &str = "Сервис скинов недоступен.";
const BAD_PNG: &str = "Нужен PNG-скин размером 64 × 64 или 64 × 32.";

pub fn steve_face() -> &'static [u8] {
    static FACE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    FACE.get_or_init(|| {
        skin_pixels(include_bytes!("../ui/steve.png")).expect("embedded Steve skin")
    })
}

pub fn skin_png(bytes: &[u8], slim: bool) -> Result<String, String> {
    let face = face_png(bytes)?;
    Ok(format!(
        "{}:{}:{}",
        face,
        if slim { "slim" } else { "wide" },
        STANDARD.encode(bytes)
    ))
}

pub fn manual_skin_png(bytes: &[u8]) -> Result<String, String> {
    // The unused columns in a slim right arm are transparent in standard skins.
    face_png(bytes)?;
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|_| BAD_PNG)?
        .into_rgba8();
    let slim = img.dimensions() == (64, 64)
        && (20..32).all(|y| img.get_pixel(54, y)[3] == 0 && img.get_pixel(55, y)[3] == 0)
        && (20..32).any(|y| img.get_pixel(53, y)[3] != 0);
    skin_png(bytes, slim)
}

pub fn skin_data(value: &str) -> Option<(Vec<u8>, bool)> {
    let (_, rest) = value.split_once(':')?;
    let (model, png) = rest.split_once(':')?;
    let bytes = STANDARD.decode(png).ok()?;
    let reader =
        image::ImageReader::with_format(std::io::Cursor::new(&bytes), image::ImageFormat::Png);
    if !matches!(reader.into_dimensions().ok()?, (64, 32 | 64)) {
        return None;
    }
    Some((bytes, model == "slim"))
}

pub fn default_skin() -> &'static [u8] {
    include_bytes!("../ui/steve.png")
}

pub fn face_png(bytes: &[u8]) -> Result<String, String> {
    skin_pixels(bytes).map(hex::encode)
}

fn skin_pixels(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let dimensions = reader.into_dimensions().map_err(|_| BAD_PNG)?;
    if !matches!(dimensions, (64, 32 | 64)) {
        return Err(BAD_PNG.into());
    }
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|_| BAD_PNG)?
        .into_rgba8();
    // Legacy skins can have the entire unused hat region filled with opaque black.
    let overlay =
        dimensions.1 == 64 || (0..16).any(|y| (32..64).any(|x| img.get_pixel(x, y)[3] < 128));
    let mut face = Vec::with_capacity(256);
    for y in 8..16 {
        for x in 8..16 {
            let mut pixel = *img.get_pixel(x, y);
            pixel[3] = 255;
            if overlay {
                pixel.blend(img.get_pixel(x + 32, y));
            }
            face.extend_from_slice(&pixel.0);
        }
    }
    Ok(face)
}

async fn get(http: &Client, url: &str, limit: usize) -> Result<Option<Vec<u8>>, &'static str> {
    let mut response = http.get(url).send().await.map_err(|_| UNAVAILABLE)?;
    match response.status() {
        StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => return Ok(None),
        StatusCode::OK => {}
        _ => return Err(UNAVAILABLE),
    }
    let mut data = Vec::new();
    while let Some(part) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        if part.len() > limit - data.len() {
            return Err(INVALID);
        }
        data.extend_from_slice(&part);
    }
    Ok(Some(data))
}

async fn json(http: &Client, url: &str) -> Result<Option<Value>, &'static str> {
    get(http, url, 65536)
        .await?
        .map(|bytes| serde_json::from_slice(&bytes).map_err(|_| INVALID))
        .transpose()
}

fn texture_url(url: &str, ely: bool) -> Result<String, &'static str> {
    // Both services can publish HTTP links. Construct only known HTTPS texture URLs.
    let path = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .ok_or(INVALID)?;
    let hash = if ely && path.starts_with("ely.by/storage/skins/") {
        path.trim_start_matches("ely.by/storage/skins/")
            .strip_suffix(".png")
            .ok_or(INVALID)?
    } else {
        path.strip_prefix("textures.minecraft.net/texture/")
            .ok_or(INVALID)?
    };
    if !(32..=64).contains(&hash.len()) || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(INVALID);
    }
    Ok(format!("https://{path}"))
}

async fn lookup(http: &Client, name: &str, ely: bool) -> Result<Option<String>, &'static str> {
    let textures = if ely {
        let Some(textures) =
            json(http, &format!("https://skinsystem.ely.by/textures/{name}")).await?
        else {
            return Ok(None);
        };
        textures
    } else {
        let Some(account) = json(
            http,
            &format!("https://api.minecraftservices.com/minecraft/profile/lookup/name/{name}"),
        )
        .await?
        else {
            return Ok(None);
        };
        let uuid = account["id"]
            .as_str()
            .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or(INVALID)?;
        let profile = json(
            http,
            &format!("https://sessionserver.mojang.com/session/minecraft/profile/{uuid}"),
        )
        .await?
        .ok_or(INVALID)?;
        let encoded = profile["properties"]
            .as_array()
            .and_then(|props| props.iter().find(|p| p["name"] == "textures"))
            .and_then(|p| p["value"].as_str())
            .ok_or(INVALID)?;
        let mut meta: Value =
            serde_json::from_slice(&STANDARD.decode(encoded).map_err(|_| INVALID)?)
                .map_err(|_| INVALID)?;
        if meta["profileId"] != uuid {
            return Err(INVALID);
        }
        meta["textures"].take()
    };
    let Some(skin) = textures.get("SKIN") else {
        return Ok(None);
    };
    let url = texture_url(skin["url"].as_str().ok_or(INVALID)?, ely)?;
    let png = get(http, &url, 512 * 1024).await?.ok_or(UNAVAILABLE)?;
    skin_png(&png, skin["metadata"]["model"] == "slim")
        .map(Some)
        .map_err(|_| BAD_PNG)
}

pub async fn fetch(name: &str, ely: bool) -> Result<Option<String>, &'static str> {
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("CollectiveLoader/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| UNAVAILABLE)?;
    tokio::time::timeout(Duration::from_secs(12), lookup(&client, name, ely))
        .await
        .map_err(|_| UNAVAILABLE)?
}

#[cfg(test)]
mod tests {
    use super::*;
    fn png(image: image::RgbaImage) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }
    #[test]
    fn default_face_is_opaque_and_ready_offline() {
        let face = steve_face();
        assert_eq!(face.len(), 8 * 8 * 4);
        assert!(face.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert_ne!(&face[..4], &face[4 * 32..4 * 32 + 4]);
    }

    #[test]
    fn head_and_hat_are_composited() {
        let mut skin = image::RgbaImage::new(64, 64);
        skin.put_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
        skin.put_pixel(41, 8, image::Rgba([4, 5, 6, 255]));
        let face = face_png(&png(skin)).unwrap();
        assert_eq!(&face[..16], "010203ff040506ff");
        assert_eq!(face.len(), 512);
    }
    #[test]
    fn legacy_opaque_hat_is_ignored() {
        let mut skin = image::RgbaImage::from_pixel(64, 32, image::Rgba([0, 0, 0, 255]));
        skin.put_pixel(8, 8, image::Rgba([11, 22, 33, 255]));
        assert!(face_png(&png(skin)).unwrap().starts_with("0b1621ff"));
        assert!(face_png(&png(image::RgbaImage::new(64, 16))).is_err());
    }
    #[test]
    fn full_skin_roundtrip_keeps_face_and_model() {
        let mut img = image::RgbaImage::new(64, 64);
        img.put_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
        let source = png(img);
        let encoded = skin_png(&source, true).unwrap();
        assert_eq!(
            encoded.split(':').next().unwrap(),
            face_png(&source).unwrap()
        );
        assert_eq!(skin_data(&encoded), Some((source, true)));
        assert!(skin_data(&face_png(&png(image::RgbaImage::new(64, 32))).unwrap()).is_none());
    }
    #[test]
    fn manual_slim_skin_is_recognized() {
        let mut img = image::RgbaImage::new(64, 64);
        img.put_pixel(53, 20, image::Rgba([1, 2, 3, 255]));
        let encoded = manual_skin_png(&png(img)).unwrap();
        assert!(skin_data(&encoded).unwrap().1);
        assert!(manual_skin_png(&png(image::RgbaImage::new(128, 128))).is_err());
    }
    #[test]
    fn known_texture_locations_only() {
        let path = format!("ely.by/storage/skins/{}.png", "a".repeat(32));
        assert_eq!(
            texture_url(&format!("http://{path}"), true).unwrap(),
            format!("https://{path}")
        );
        assert!(texture_url(&format!("http://{path}"), false).is_err());
        assert!(texture_url("https://any.example/skin.png", true).is_err());
    }
}

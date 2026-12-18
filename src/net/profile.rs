//! Editing the public profile through the identity service. Name: `POST
//! /identity/v3/user/username/{username}` (`UserProfileUpdateRequest`, mask `name`).
//! Picture: upload the JPEG to `image-upload.spotify.com` for an `uploadToken`,
//! then `POST /identity/v3/profile-image/{username}/{uploadToken}`; `DELETE
//! /identity/v3/profile-image/{username}` removes it.

use anyhow::{Context, Result, bail};
use reqwest::Method;

use super::library::encode_path;
use super::pb::Writer;
use super::spclient::{Request, SpClient};

const IMAGE_UPLOAD_URL: &str = "https://image-upload.spotify.com/v4/user-profile";

/// Side of the square picture sent to Spotify, in pixels.
const PICTURE_SIZE: u32 = 640;
/// Larger files are refused before decoding (a photo, not a poster).
const MAX_PICTURE_FILE: usize = 25 * 1024 * 1024;

/// `UserProfileUpdateRequest { mask: FieldMask { paths: ["name"] },
/// profile: UserProfile { name: StringValue { value } } }`.
fn name_update_request(name: &str) -> Vec<u8> {
    let mut mask = Writer::new();
    mask.string(1, "name");
    let mut value = Writer::new();
    value.string(1, name);
    let mut profile = Writer::new();
    profile.message(2, &value);
    let mut request = Writer::new();
    request.message(1, &mask).message(2, &profile);
    request.finish()
}

/// Changes the name shown on the profile.
pub async fn set_display_name(sp: &SpClient, username: &str, name: &str) -> Result<()> {
    sp.send(Request {
        method: Method::POST,
        url: sp.url(&format!("/identity/v3/user/username/{}", encode_path(username))),
        body: Some(name_update_request(name)),
        content_type: "application/x-protobuf",
        accept: "",
        headers: vec![],
    })
    .await
    .context("profile name")?;
    Ok(())
}

/// Uploads a JPEG for the profile; gives the token that attaches it.
pub async fn upload_picture(sp: &SpClient, jpeg: Vec<u8>) -> Result<String> {
    let answer = sp
        .send(Request {
            method: Method::POST,
            url: IMAGE_UPLOAD_URL.to_string(),
            body: Some(jpeg),
            content_type: "image/jpeg",
            accept: "application/json",
            headers: vec![],
        })
        .await
        .context("profile picture upload")?;
    upload_token(&answer)
}

/// Uploads a JPEG and attaches it to the profile.
pub async fn set_picture(sp: &SpClient, username: &str, jpeg: Vec<u8>) -> Result<()> {
    let token = upload_picture(sp, jpeg).await?;
    sp.send(Request {
        method: Method::POST,
        url: sp.url(&format!(
            "/identity/v3/profile-image/{}/{}",
            encode_path(username),
            encode_path(&token)
        )),
        body: None,
        content_type: "",
        accept: "",
        headers: vec![],
    })
    .await
    .context("profile picture")?;
    Ok(())
}

/// Removes the profile picture.
pub async fn remove_picture(sp: &SpClient, username: &str) -> Result<()> {
    sp.send(Request {
        method: Method::DELETE,
        url: sp.url(&format!("/identity/v3/profile-image/{}", encode_path(username))),
        body: None,
        content_type: "",
        accept: "",
        headers: vec![],
    })
    .await
    .context("profile picture removal")?;
    Ok(())
}

fn upload_token(answer: &[u8]) -> Result<String> {
    let v: serde_json::Value = serde_json::from_slice(answer).context("image upload answer")?;
    match v.get("uploadToken").and_then(|t| t.as_str()) {
        Some(t) if !t.is_empty() => Ok(t.to_string()),
        _ => bail!("image upload: no uploadToken in the answer"),
    }
}

/// Turns any picture file (JPEG, PNG, WebP) into what the profile expects: a
/// centered square, `PICTURE_SIZE` wide, as a JPEG. Also gives the RGBA
/// pixels, for a preview before saving.
pub fn prepare_picture(file: &[u8]) -> Result<(Vec<u8>, image::RgbaImage)> {
    if file.len() > MAX_PICTURE_FILE {
        bail!("the picture is too large (25 MB at most)");
    }
    let img = image::load_from_memory(file).context("not a picture Spotfox can read (JPEG, PNG or WebP)")?;
    let side = img.width().min(img.height());
    if side < 32 {
        bail!("the picture is too small");
    }
    let square = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
    let size = side.min(PICTURE_SIZE);
    let square = square.resize_exact(size, size, image::imageops::FilterType::CatmullRom);
    let rgb = square.to_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&rgb)
        .context("JPEG encoding")?;
    Ok((jpeg, square.to_rgba8()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_request_matches_the_desktop_client_bytes() {
        let expected = [
            0x0a, 0x06, 0x0a, 0x04, b'n', b'a', b'm', b'e', 0x12, 0x07, 0x12, 0x05, 0x0a, 0x03, b'F', b'o', b'o',
        ];
        assert_eq!(name_update_request("Foo"), expected);
    }

    #[test]
    fn a_name_longer_than_127_bytes_gets_multi_byte_lengths() {
        let name = "x".repeat(200);
        let body = name_update_request(&name);
        // StringValue: key, length 200 as a two-byte varint, then the text.
        let at = body.len() - 200 - 3;
        assert_eq!(&body[at..at + 3], &[0x0a, 0xc8, 0x01]);
        assert!(body.ends_with(name.as_bytes()));
    }

    #[test]
    fn the_upload_token_is_read_from_the_answer() {
        assert_eq!(upload_token(br#"{"uploadToken":"abc"}"#).unwrap(), "abc");
        assert!(upload_token(br#"{"other":1}"#).is_err());
        assert!(upload_token(b"not json").is_err());
    }

    #[test]
    fn a_wide_picture_becomes_a_centered_square_jpeg() {
        let mut png = Vec::new();
        image::DynamicImage::new_rgb8(1200, 800)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let (jpeg, preview) = prepare_picture(&png).unwrap();
        assert_eq!(&jpeg[..2], &[0xff, 0xd8], "a JPEG starts with SOI");
        assert_eq!((preview.width(), preview.height()), (640, 640));
        let decoded = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (640, 640));
    }

    #[test]
    fn a_file_that_is_not_a_picture_is_refused() {
        assert!(prepare_picture(b"hello").is_err());
    }
}

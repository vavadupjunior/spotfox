//! Saving a track as an MP3 file.

use super::*;

pub(super) fn sanitize_filename(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        let c = match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            c => c,
        };
        if c.is_whitespace() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    let mut s = out.trim().trim_end_matches('.').to_string();
    if s.is_empty() {
        s = "track".into();
    }
    if s.chars().count() > 120 {
        s = s.chars().take(120).collect();
    }
    s
}

/// The Windows "Save as" and "Open" file dialogs.
#[cfg(target_os = "windows")]
pub(super) mod file_dialog {
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::ptr;

    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: *mut c_void,
        h_instance: *mut c_void,
        filter: *const u16,
        custom_filter: *mut u16,
        max_cust_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        def_ext: *const u16,
        cust_data: isize,
        hook: *mut c_void,
        template_name: *const u16,
        reserved: *mut c_void,
        reserved2: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetSaveFileNameW(ofn: *mut OpenFileNameW) -> i32;
        fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetForegroundWindow() -> *mut c_void;
    }
    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
        fn CoUninitialize();
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    // OFN_* flags.
    const EXPLORER: u32 = 0x0008_0000;
    const OVERWRITE_PROMPT: u32 = 0x0000_0002;
    const PATH_MUST_EXIST: u32 = 0x0000_0800;
    const FILE_MUST_EXIST: u32 = 0x0000_1000;
    const NO_CHANGE_DIR: u32 = 0x0000_0008;

    /// Shows the dialog; `filter` is the Win32 "Label\0*.ext\0...\0\0" list.
    fn run(save: bool, title: &str, filter: &str, def_ext: &str, default_filename: &str) -> Option<PathBuf> {
        let mut file_buf = vec![0u16; 1024];
        for (i, u) in default_filename.encode_utf16().enumerate() {
            if i + 2 >= file_buf.len() {
                break;
            }
            file_buf[i] = u;
        }
        let filter: Vec<u16> = filter.encode_utf16().collect();
        let title = wide(title);
        let def_ext = wide(def_ext);
        let flags = if save {
            EXPLORER | OVERWRITE_PROMPT | PATH_MUST_EXIST | NO_CHANGE_DIR
        } else {
            EXPLORER | FILE_MUST_EXIST | PATH_MUST_EXIST | NO_CHANGE_DIR
        };
        let mut ofn = OpenFileNameW {
            l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            hwnd_owner: unsafe { GetForegroundWindow() },
            h_instance: ptr::null_mut(),
            filter: filter.as_ptr(),
            custom_filter: ptr::null_mut(),
            max_cust_filter: 0,
            filter_index: 1,
            file: file_buf.as_mut_ptr(),
            max_file: file_buf.len() as u32,
            file_title: ptr::null_mut(),
            max_file_title: 0,
            initial_dir: ptr::null(),
            title: title.as_ptr(),
            flags,
            file_offset: 0,
            file_extension: 0,
            def_ext: if def_ext.len() > 1 {
                def_ext.as_ptr()
            } else {
                ptr::null()
            },
            cust_data: 0,
            hook: ptr::null_mut(),
            template_name: ptr::null(),
            reserved: ptr::null_mut(),
            reserved2: 0,
            flags_ex: 0,
        };
        unsafe {
            let init = CoInitializeEx(ptr::null_mut(), 2);
            let ok = if save {
                GetSaveFileNameW(&mut ofn)
            } else {
                GetOpenFileNameW(&mut ofn)
            };
            if init >= 0 {
                CoUninitialize();
            }
            if ok == 0 {
                return None;
            }
        }
        let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..len])))
    }

    /// Asks where to save a track as MP3.
    pub fn save_mp3(default_filename: &str) -> Option<PathBuf> {
        run(
            true,
            "Save track as MP3",
            "MP3 Audio (*.mp3)\0*.mp3\0All Files (*.*)\0*.*\0\0",
            "mp3",
            default_filename,
        )
    }

    /// Asks for a profile picture file.
    pub fn open_picture() -> Option<PathBuf> {
        run(
            false,
            "Choose a profile picture",
            "Pictures (*.jpg, *.jpeg, *.png, *.webp)\0*.jpg;*.jpeg;*.png;*.webp\0All Files (*.*)\0*.*\0\0",
            "",
            "",
        )
    }
}

/// macOS and Linux: native dialogs through rfd (the desktop portal on Linux).
/// Called from a worker thread; rfd runs the dialog where the system requires.
#[cfg(not(target_os = "windows"))]
pub(super) mod file_dialog {
    use std::path::PathBuf;

    pub fn save_mp3(default_filename: &str) -> Option<PathBuf> {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Save track as MP3")
            .add_filter("MP3 Audio", &["mp3"])
            .set_file_name(default_filename);
        futures::executor::block_on(dialog.save_file()).map(|file| file.path().to_path_buf())
    }

    pub fn open_picture() -> Option<PathBuf> {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Choose a profile picture")
            .add_filter("Pictures", &["jpg", "jpeg", "png", "webp"]);
        futures::executor::block_on(dialog.pick_file()).map(|file| file.path().to_path_buf())
    }
}

pub(super) fn pick_save_path(default_filename: &str) -> Option<std::path::PathBuf> {
    file_dialog::save_mp3(default_filename)
}

pub(super) async fn save_track_to_mp3(
    streams: Arc<StreamClient>,
    uri: String,
    bitrate: u16,
    name: String,
) -> anyhow::Result<Option<std::path::PathBuf>> {
    let base = sanitize_filename(&name);
    let default_filename = format!("{base}.mp3");
    let Some(mut path) = tokio::task::spawn_blocking(move || pick_save_path(&default_filename)).await? else {
        return Ok(None);
    };
    if !path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mp3"))
    {
        path.set_extension("mp3");
    }

    let audio = streams.get_audio(&uri, bitrate).await?;
    let audio_bytes = audio.ogg;
    let out = path.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let (pcm, sample_rate, channels) = if audio_bytes.starts_with(b"fLaC") {
            crate::flac_source::decode_flac_to_i16(&audio_bytes)?
        } else {
            decode_ogg_vorbis(&audio_bytes)?
        };
        let mp3 = encode_pcm_to_mp3(&pcm, sample_rate, channels)?;
        std::fs::write(&out, &mp3)?;
        log::info!("MP3: {} bytes ({} Hz, {} channels)", mp3.len(), sample_rate, channels);
        Ok(())
    })
    .await??;
    Ok(Some(path))
}

pub(super) fn decode_ogg_vorbis(ogg: &[u8]) -> anyhow::Result<(Vec<i16>, u32, u8)> {
    let cursor = std::io::Cursor::new(ogg);
    let mut reader =
        lewton::inside_ogg::OggStreamReader::new(cursor).map_err(|e| anyhow::anyhow!("OGG decoding: {e}"))?;
    let channels = reader.ident_hdr.audio_channels;
    let sample_rate = reader.ident_hdr.audio_sample_rate;
    let mut pcm = Vec::new();
    loop {
        match reader.read_dec_packet_itl() {
            Ok(Some(packet)) => pcm.extend_from_slice(&packet),
            Ok(None) => break,
            Err(e) => {
                // Some Spotify files have trailing bytes after the last Ogg
                // page: keep what was decoded unless nothing was.
                if pcm.is_empty() {
                    return Err(anyhow::anyhow!("OGG decoding: {e:?}"));
                }
                log::warn!("OGG decoding: ignoring imperfect end of stream ({e:?})");
                break;
            }
        }
    }
    Ok((pcm, sample_rate, channels))
}

pub(super) fn encode_pcm_to_mp3(pcm: &[i16], sample_rate: u32, channels: u8) -> anyhow::Result<Vec<u8>> {
    let settings = sori_mp3_enc::Settings::new(sample_rate, channels, sori_mp3_enc::Quality::HighQuality);
    sori_mp3_enc::encode_i16(&settings, pcm).map_err(|e| anyhow::anyhow!("MP3 encoding: {e}"))
}

impl Controller {
    pub(super) fn save_track(&self, uri: String, name: String) {
        let Some(streams) = self.streams.clone() else {
            self.shared.toast("The player isn't ready yet");
            return;
        };
        let bitrate = self.config.bitrate;
        let shared = self.shared.clone();
        tokio::spawn(async move {
            match save_track_to_mp3(streams, uri, bitrate, name).await {
                Ok(Some(path)) => {
                    let fname = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("track.mp3")
                        .to_string();
                    log::info!("track saved: {}", path.display());
                    shared.toast(format!("Saved: {fname}"));
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn!("save track: {e:#}");
                    shared.toast(format!("Couldn't save: {e}"));
                }
            }
        });
    }
}

/// Asks the user for a picture file.
pub(super) fn pick_picture_path() -> Option<std::path::PathBuf> {
    file_dialog::open_picture()
}

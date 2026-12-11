//! File classification by extension (content sniffing comes from ExifTool's FileType later).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaClass {
    /// Browser-displayable or easily decoded still image.
    Image,
    /// Still image that needs a special decoder (HEIC, AVIF, JXL, EXR, HDR, PSD).
    ImageSpecial,
    Raw,
    Video,
    InstaPhoto,
    InstaVideo,
    InstaProxy,
    Sidecar,
    Audio,
    Other,
}

impl MediaClass {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaClass::Image => "image",
            MediaClass::ImageSpecial => "image_special",
            MediaClass::Raw => "raw",
            MediaClass::Video => "video",
            MediaClass::InstaPhoto => "insta_photo",
            MediaClass::InstaVideo => "insta_video",
            MediaClass::InstaProxy => "insta_proxy",
            MediaClass::Sidecar => "sidecar",
            MediaClass::Audio => "audio",
            MediaClass::Other => "other",
        }
    }

    pub fn parse(s: &str) -> MediaClass {
        match s {
            "image" => MediaClass::Image,
            "image_special" => MediaClass::ImageSpecial,
            "raw" => MediaClass::Raw,
            "video" => MediaClass::Video,
            "insta_photo" => MediaClass::InstaPhoto,
            "insta_video" => MediaClass::InstaVideo,
            "insta_proxy" => MediaClass::InstaProxy,
            "sidecar" => MediaClass::Sidecar,
            "audio" => MediaClass::Audio,
            _ => MediaClass::Other,
        }
    }

    pub fn is_still(self) -> bool {
        matches!(
            self,
            MediaClass::Image | MediaClass::ImageSpecial | MediaClass::Raw | MediaClass::InstaPhoto
        )
    }

    pub fn is_motion(self) -> bool {
        matches!(
            self,
            MediaClass::Video | MediaClass::InstaVideo | MediaClass::InstaProxy
        )
    }

    /// Files worth indexing at all (everything else is ignored by the scanner).
    pub fn indexed(self) -> bool {
        !matches!(self, MediaClass::Other)
    }
}

pub fn classify(ext_lower: &str) -> MediaClass {
    match ext_lower {
        "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff" => MediaClass::Image,
        "heic" | "heif" | "hif" | "avif" | "jxl" | "exr" | "hdr" | "psd" => MediaClass::ImageSpecial,
        "dng" | "cr2" | "cr3" | "crw" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "raf" | "orf" | "rw2" | "pef"
        | "srw" | "x3f" | "3fr" | "iiq" | "erf" | "kdc" | "mef" | "mos" | "mrw" | "rwl" | "gpr" => MediaClass::Raw,
        "mp4" | "m4v" | "mov" | "qt" | "mkv" | "avi" | "wmv" | "3gp" | "3g2" | "mts" | "m2ts" | "ts" | "webm"
        | "flv" | "mpg" | "mpeg" | "vob" => MediaClass::Video,
        "insp" => MediaClass::InstaPhoto,
        "insv" => MediaClass::InstaVideo,
        "lrv" => MediaClass::InstaProxy,
        "xmp" | "aae" | "json" => MediaClass::Sidecar,
        "mp3" | "flac" | "m4a" | "aac" | "wav" | "ogg" | "opus" | "wma" | "ape" | "alac" => MediaClass::Audio,
        _ => MediaClass::Other,
    }
}

/// Folder and file names the scanner always skips.
pub fn skip_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "$recycle.bin"
            | "system volume information"
            | "thumbs.db"
            | "desktop.ini"
            | ".ds_store"
            | "@eadir"
            | ".alight-quarantine"
            | "found.000"
    ) || lower.starts_with("._")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies() {
        assert_eq!(classify("heic"), MediaClass::ImageSpecial);
        assert_eq!(classify("cr3"), MediaClass::Raw);
        assert_eq!(classify("insv"), MediaClass::InstaVideo);
        assert_eq!(classify("exe"), MediaClass::Other);
        assert!(skip_name("Thumbs.db"));
        assert!(skip_name("._IMG_0001.JPG"));
    }
}

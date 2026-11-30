use crate::state::{SortOrder, WrapBehavior, canonical_key};
use std::cmp::Ordering;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Media type classification for folder indexing and dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
}

pub const SUPPORTED_IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "insp", "gif", "webp", "bmp", "tif", "tiff", "ico", "tga", "pnm", "pbm",
    "pgm", "ppm", "pam", "qoi", "hdr", "exr", "ff", "dds", "svg", "svgz", "jxl",
];

pub const SUPPORTED_VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "avi", "m4v", "ts", "mts", "m2ts", "flv", "wmv", "ogv", "3gp",
];

pub fn media_kind_for_path(path: &Path) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if SUPPORTED_IMAGE_EXTENSIONS.contains(&ext.as_str()) {
        Some(MediaKind::Image)
    } else if SUPPORTED_VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

pub fn is_supported_video_path(path: &Path) -> bool {
    matches!(media_kind_for_path(path), Some(MediaKind::Video))
}

pub fn is_supported_media_path(path: &Path, include_videos: bool) -> bool {
    match media_kind_for_path(path) {
        Some(MediaKind::Image) => true,
        Some(MediaKind::Video) => include_videos,
        None => false,
    }
}

#[derive(Debug, Clone)]
pub struct FolderIndex {
    pub dir: PathBuf,
    pub entries: Vec<PathBuf>,
}

impl FolderIndex {
    pub fn empty(dir: PathBuf) -> Self {
        Self {
            dir,
            entries: Vec::new(),
        }
    }

    pub fn scan(dir: &Path, sort_order: SortOrder, include_videos: bool) -> io::Result<Self> {
        let mut items: Vec<(PathBuf, String, SystemTime)> = Vec::new();
        let need_mtime = matches!(
            sort_order,
            SortOrder::ModifiedNewest | SortOrder::ModifiedOldest
        );

        for entry_res in fs::read_dir(dir)? {
            let Ok(entry) = entry_res else {
                continue;
            };
            let path = entry.path();
            if !path.is_file() || !is_supported_media_path(&path, include_videos) {
                continue;
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let modified = if need_mtime {
                entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(UNIX_EPOCH)
            } else {
                UNIX_EPOCH
            };
            items.push((path, file_name, modified));
        }

        items.sort_by(|a, b| compare_entries(sort_order, a, b));

        Ok(Self {
            dir: dir.to_path_buf(),
            entries: items.into_iter().map(|(path, _, _)| path).collect(),
        })
    }

    pub fn index_of(&self, target: &Path) -> Option<usize> {
        if let Some(pos) = self.entries.iter().position(|p| p == target) {
            return Some(pos);
        }
        let target_key = canonical_key(target);
        self.entries
            .iter()
            .position(|p| canonical_key(p) == target_key)
    }
}

fn compare_entries(
    sort_order: SortOrder,
    a: &(PathBuf, String, SystemTime),
    b: &(PathBuf, String, SystemTime),
) -> Ordering {
    match sort_order {
        SortOrder::Natural => natord::compare_ignore_case(&a.1, &b.1).then_with(|| a.1.cmp(&b.1)),
        SortOrder::NameAscii => a.1.cmp(&b.1),
        SortOrder::ModifiedNewest => {
            b.2.cmp(&a.2)
                .then_with(|| natord::compare_ignore_case(&a.1, &b.1))
        }
        SortOrder::ModifiedOldest => {
            a.2.cmp(&b.2)
                .then_with(|| natord::compare_ignore_case(&a.1, &b.1))
        }
    }
}

pub fn step_index(current: usize, delta: isize, len: usize, wrap: WrapBehavior) -> Option<usize> {
    if len <= 1 || current >= len || delta == 0 {
        return None;
    }

    match wrap {
        WrapBehavior::WrapAround => {
            let next = (current as isize + delta).rem_euclid(len as isize) as usize;
            if next == current { None } else { Some(next) }
        }
        WrapBehavior::StopAtEnds => {
            let next = current as isize + delta;
            if next < 0 || next >= len as isize {
                None
            } else {
                Some(next as usize)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    fn temp_folder(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("viewalpha_folder_test_{name}_{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn natural_sort_orders_numbers_humanly_and_filters_media() {
        let dir = temp_folder("natural");
        for name in [
            "img10.png",
            "img2.png",
            "img1.png",
            "notes.txt",
            "movie.mp4",
            "pano.insp",
        ] {
            fs::write(dir.join(name), b"stub").unwrap();
        }
        fs::create_dir_all(dir.join("nested.png")).unwrap();

        let images_only = FolderIndex::scan(&dir, SortOrder::Natural, false).unwrap();
        let names: Vec<_> = images_only
            .entries
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec!["img1.png", "img2.png", "img10.png", "pano.insp"]
        );

        let with_videos = FolderIndex::scan(&dir, SortOrder::Natural, true).unwrap();
        let all_names: Vec<_> = with_videos
            .entries
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            all_names,
            vec![
                "img1.png",
                "img2.png",
                "img10.png",
                "movie.mp4",
                "pano.insp"
            ]
        );

        let ascii = FolderIndex::scan(&dir, SortOrder::NameAscii, false).unwrap();
        let ascii_names: Vec<_> = ascii
            .entries
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            ascii_names,
            vec!["img1.png", "img10.png", "img2.png", "pano.insp"]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn modified_sort_orders_by_mtime() {
        let dir = temp_folder("mtime");
        fs::write(dir.join("older.png"), b"a").unwrap();
        thread::sleep(Duration::from_millis(20));
        fs::write(dir.join("newer.png"), b"b").unwrap();

        let newest = FolderIndex::scan(&dir, SortOrder::ModifiedNewest, true).unwrap();
        let newest_names: Vec<_> = newest
            .entries
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(newest_names, vec!["newer.png", "older.png"]);

        let oldest = FolderIndex::scan(&dir, SortOrder::ModifiedOldest, true).unwrap();
        let oldest_names: Vec<_> = oldest
            .entries
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(oldest_names, vec!["older.png", "newer.png"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn step_index_handles_wrap_and_stop() {
        assert_eq!(step_index(0, -1, 3, WrapBehavior::WrapAround), Some(2));
        assert_eq!(step_index(2, 1, 3, WrapBehavior::WrapAround), Some(0));

        assert_eq!(step_index(0, -1, 3, WrapBehavior::StopAtEnds), None);
        assert_eq!(step_index(2, 1, 3, WrapBehavior::StopAtEnds), None);
        assert_eq!(step_index(1, 1, 3, WrapBehavior::StopAtEnds), Some(2));

        assert_eq!(step_index(0, 1, 1, WrapBehavior::WrapAround), None);
        assert_eq!(step_index(0, 1, 0, WrapBehavior::WrapAround), None);
    }
}

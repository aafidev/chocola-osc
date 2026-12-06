use std::process::Command;
use std::path::Path;

/// Only http(s) URLs go to yt-dlp; anything else (e.g. a value starting with
/// `-`) could be read as an option.
fn check_url(url: &str) -> Result<(), String> {
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        Ok(())
    } else {
        Err("Only http(s) links can be downloaded.".to_string())
    }
}

/// Video title as a filesystem-safe file stem.
pub fn get_title(url: &str) -> Result<String, String> {
    check_url(url)?;
    let output = Command::new("yt-dlp")
        .arg("--get-title")
        .arg("--")
        .arg(url)
        .output()
        .map_err(|e| format!("Failed to start yt-dlp for title: {e}"))?;
    if !output.status.success() {
        return Err(format!("yt-dlp failed to get title: {}", String::from_utf8_lossy(&output.stderr)));
    }
    let forbidden = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim()
        .chars()
        .map(|c| if forbidden.contains(&c) { '_' } else { c })
        .collect())
}

/// Downloads audio from a YouTube URL using yt-dlp.
/// Returns the filename on success, or an error string if failed.
pub fn download_youtube_audio(url: &str, output_dir: &Path) -> Result<String, String> {
    let filename = format!("{}.mp3", get_title(url)?);
    let output_path = output_dir.join(&filename);
    let mut cmd = Command::new("yt-dlp");
    cmd.arg("-x") // extract audio
        .arg("--audio-format").arg("mp3")
        .arg("-o").arg(output_path.as_os_str());
    // Add cookies.txt if it exists
    if std::path::Path::new("cookies.txt").exists() {
        cmd.arg("--cookies").arg("cookies.txt");
    }
    cmd.arg("--").arg(url);
    let status = cmd.status()
        .map_err(|e| format!("Failed to start yt-dlp: {e}"))?;
    if status.success() {
        Ok(filename)
    } else {
        Err(format!("yt-dlp failed with exit code: {}", status))
    }
}

/// A YouTube video id: exactly 11 of `[A-Za-z0-9_-]`.
fn is_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Parses `id|title` lines. The URL is rebuilt from the validated id, so an
/// uploader-chosen title (which may contain `|`) can never change the link.
fn parse_search_output(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter_map(|line| {
            let (id, title) = line.split_once('|')?;
            let id = id.trim();
            is_video_id(id).then(|| {
                (title.trim().to_string(), format!("https://www.youtube.com/watch?v={id}"))
            })
        })
        .collect()
}

/// Searches YouTube for the given query using yt-dlp and returns a list of video titles and URLs.
pub fn search_youtube(query: &str, max_results: usize) -> Result<Vec<(String, String)>, String> {
    let search_arg = format!("ytsearch{}:{}", max_results, query);
    let output = Command::new("yt-dlp")
        .arg("--print")
        .arg("%(id)s|%(title)s")
        .arg("--")
        .arg(&search_arg)
        .output()
        .map_err(|e| format!("Failed to start yt-dlp for search: {e}"))?;
    if !output.status.success() {
        return Err(format!("yt-dlp search failed: {}", String::from_utf8_lossy(&output.stderr)));
    }
    Ok(parse_search_output(&String::from_utf8_lossy(&output.stdout)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_with_pipe_cannot_replace_url() {
        let out = "dQw4w9WgXcQ|Song | https://evil.example/#\nnot-an-id|x\n--config-x|y\n";
        let r = parse_search_output(out);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].0, "Song | https://evil.example/#");
        assert_eq!(r[0].1, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
    }

    #[test]
    fn non_http_urls_are_rejected() {
        assert!(check_url("--config-locations=x").is_err());
        assert!(check_url("file:///C:/x").is_err());
        assert!(check_url("https://youtu.be/dQw4w9WgXcQ").is_ok());
    }
}

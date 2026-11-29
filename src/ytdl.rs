use std::process::Command;
use std::path::Path;

/// Downloads audio from a YouTube URL using yt-dlp.
/// Returns the filename on success, or an error string if failed.
pub fn download_youtube_audio(url: &str, output_dir: &Path) -> Result<String, String> {
    // Use yt-dlp to get the title first
    let output = Command::new("yt-dlp")
        .arg("--get-title")
        .arg(url)
        .output()
        .map_err(|e| format!("Failed to start yt-dlp for title: {e}"))?;
    if !output.status.success() {
        return Err(format!("yt-dlp failed to get title: {}", String::from_utf8_lossy(&output.stderr)));
    }
    // Sanitize the title for filesystem safety
    let mut title = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let forbidden = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    title = title.chars().map(|c| if forbidden.contains(&c) { '_' } else { c }).collect();
    let filename = format!("{}.mp3", title);
    let output_path = output_dir.join(&filename);
    let output_str = output_path.as_os_str();
    let mut cmd = Command::new("yt-dlp");
    cmd.arg("-x") // extract audio
        .arg("--audio-format").arg("mp3")
        .arg("-o").arg(output_str)
        .arg(url);
    // Add cookies.txt if it exists
    if std::path::Path::new("cookies.txt").exists() {
        cmd.arg("--cookies").arg("cookies.txt");
    }
    let status = cmd.status()
        .map_err(|e| format!("Failed to start yt-dlp: {e}"))?;
    if status.success() {
        Ok(filename)
    } else {
        Err(format!("yt-dlp failed with exit code: {}", status))
    }
}

/// Searches YouTube for the given query using yt-dlp and returns a list of video titles and URLs.
pub fn search_youtube(query: &str, max_results: usize) -> Result<Vec<(String, String)>, String> {
    let search_arg = format!("ytsearch{}:{}", max_results, query);
    let output = Command::new("yt-dlp")
        .arg(&search_arg)
        .arg("--print")
        .arg("%(title)s|%(webpage_url)s")
        .output()
        .map_err(|e| format!("Failed to start yt-dlp for search: {e}"))?;
    if !output.status.success() {
        return Err(format!("yt-dlp search failed: {}", String::from_utf8_lossy(&output.stderr)));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut results = Vec::new();
    for line in stdout.lines() {
        if let Some((title, url)) = line.split_once('|') {
            results.push((title.trim().to_string(), url.trim().to_string()));
        }
    }
    Ok(results)
}

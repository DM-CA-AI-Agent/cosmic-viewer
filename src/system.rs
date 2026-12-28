//! Formatting for the details panel and COSMIC's wallpaper settings, taken from
//! the libcosmic app.

use std::fmt::Write as _;
use std::path::PathBuf;

pub fn friendly_type_name(ext: &str) -> String {
    match ext.to_lowercase().as_str() {
        "jpg" | "jpeg" => "JPEG image",
        "png" => "PNG image",
        "gif" => "GIF image",
        "webp" => "WebP image",
        "bmp" => "BMP image",
        "tiff" | "tif" => "TIFF image",
        "ico" => "ICO image",
        "avif" => "AVIF image",
        "hdr" => "HDR image",
        "jxl" => "JPEG XL image",
        "ppm" => "PPM image",
        "pgm" => "PGM image",
        "pbm" => "PBM image",
        "pnm" => "PNM image",
        "qoi" => "QOI image",
        "ff" | "farbfeld" => "Farbfeld image",
        "svg" => "SVG image",
        "heif" | "heic" => "HEIF image",
        _ => "Image",
    }
    .to_string()
}

#[allow(clippy::cast_precision_loss)]
pub fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * KB;
    const GB: f64 = 1024.0 * MB;

    let human_readable = if bytes as f64 >= GB {
        format!("{:.1} GB", bytes as f64 / GB)
    } else if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.1} KB", bytes as f64 / KB)
    } else {
        format!("{bytes} B")
    };

    format!("{human_readable} ({} bytes)", format_number(bytes))
}

fn format_number(num: u64) -> String {
    let s = num.to_string();
    let mut result = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().enumerate() {
        if idx > 0 && (s.len() - idx).is_multiple_of(3) {
            result.push(',');
        }

        result.push(ch);
    }
    result
}

pub fn format_system_time(time: std::time::SystemTime) -> Option<String> {
    jiff::ZonedDateTime::try_from(time)
        .ok()
        .map(|time| time.strftime("%a %d %b %Y %I:%M:%S %p %Z").to_string())
}

pub fn is_cosmic_desktop() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.to_uppercase().contains("COSMIC"))
}

pub fn get_cosmic_outputs() -> Vec<String> {
    if let Ok(output) = std::process::Command::new("cosmic-randr")
        .arg("list")
        .output()
        && output.status.success()
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stripped = strip_ansi_codes(&stdout);
        stripped
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.contains("(enabled)") || line.contains("(disabled)") {
                    line.split_whitespace().next().map(String::from)
                } else {
                    None
                }
            })
            .collect()
    } else {
        Vec::new()
    }
}

fn strip_ansi_codes(s: &str) -> String {
    let mut result = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                while let Some(&next) = chars.peek() {
                    chars.next();
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            result.push(c);
        }
    }

    result
}

pub fn set_wallpaper_cosmic_on(path: &std::path::Path, output: Option<&str>) -> Result<(), String> {
    let config_dir = dirs::config_dir()
        .ok_or("Could not find config directory")?
        .join("cosmic/com.system76.CosmicBackground/v1");

    std::fs::create_dir_all(&config_dir)
        .map_err(|e| format!("Failed to create config directory: {e}"))?;

    let path_str = path.to_string_lossy();

    let (config_filename, output_field) = output.map_or_else(
        || ("all".to_string(), "all".to_string()),
        |name| (format!("output.{name}"), name.to_string()),
    );

    let config_path = config_dir.join(&config_filename);

    let same_on_all_path = config_dir.join("same-on-all");
    if let Some(output_name) = output {
        std::fs::write(&same_on_all_path, "false\n")
            .map_err(|e| format!("Failed to write same-on-all: {e}"))?;

        update_backgrounds_list(&config_dir, output_name)?;
    } else {
        std::fs::write(&same_on_all_path, "true\n")
            .map_err(|e| format!("Failed to write same-on-all: {e}"))?;
    }

    let content = if config_path.exists() {
        let existing = std::fs::read_to_string(&config_path)
            .map_err(|e| format!("Failed to read config: {e}"))?;
        update_source_in_config(&existing, &path_str)
    } else {
        format!(
            r#"(
    output: "{output_field}",
    source: Path("{path_str}"),
    filter_by_theme: false,
    rotation_frequency: 300,
    filter_method: Lanczos,
    scaling_mode: Zoom,
    sampling_method: Alphanumeric,
)
"#
        )
    };

    std::fs::write(&config_path, content)
        .map_err(|e| format!("Failed to write config file: {e}"))?;

    add_to_cosmic_settings_custom_images(path)?;

    Ok(())
}

fn add_to_cosmic_settings_custom_images(path: &std::path::Path) -> Result<(), String> {
    let config_dir = dirs::config_dir()
        .ok_or("Could not find config directory")?
        .join("cosmic/com.system76.CosmicSettings.Wallpaper/v1");

    std::fs::create_dir_all(&config_dir)
        .map_err(|e| format!("Failed to create config directory: {e}"))?;

    let custom_images_path = config_dir.join("custom-images");

    let mut custom_images: Vec<PathBuf> = std::fs::read_to_string(&custom_images_path)
        .ok()
        .and_then(|content| parse_path_list(&content))
        .unwrap_or_default();

    let path_buf = path.to_path_buf();
    if !custom_images.contains(&path_buf) {
        custom_images.push(path_buf);
    }

    // Remove any duplicates
    let mut seen = std::collections::HashSet::new();
    custom_images.retain(|p| seen.insert(p.clone()));

    let content = format!(
        "[\n    {},\n]",
        custom_images
            .iter()
            .map(|p| format!("\"{}\"", p.display()))
            .collect::<Vec<_>>()
            .join(",\n    ")
    );
    std::fs::write(&custom_images_path, content)
        .map_err(|e| format!("Failed to write custom-images: {e}"))?;

    Ok(())
}

fn parse_path_list(content: &str) -> Option<Vec<PathBuf>> {
    let trimmed = content.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        let inner = &trimmed[1..trimmed.len() - 1];
        Some(
            inner
                .split(',')
                .filter_map(|s| {
                    let s = s.trim().trim_matches('"');
                    if s.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(s))
                    }
                })
                .collect(),
        )
    } else {
        None
    }
}

fn update_backgrounds_list(config_dir: &std::path::Path, output_name: &str) -> Result<(), String> {
    let backgrounds_path = config_dir.join("backgrounds");
    let mut backgrounds: Vec<String> = std::fs::read_to_string(&backgrounds_path)
        .ok()
        .and_then(|content| parse_backgrounds_list(&content))
        .unwrap_or_default();

    if !backgrounds.contains(&output_name.to_string()) {
        backgrounds.push(output_name.to_string());
        let content = format!(
            "[\n    {},\n]",
            backgrounds
                .iter()
                .map(|s| format!("\"{s}\""))
                .collect::<Vec<_>>()
                .join(",\n    ")
        );
        std::fs::write(&backgrounds_path, content)
            .map_err(|e| format!("Failed to write backgrounds: {e}"))?;
    }

    Ok(())
}

fn parse_backgrounds_list(content: &str) -> Option<Vec<String>> {
    let trimmed = content.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') {
        let inner = &trimmed[1..trimmed.len() - 1];
        Some(
            inner
                .split(',')
                .filter_map(|s| {
                    let s = s.trim().trim_matches('"');
                    if s.is_empty() {
                        None
                    } else {
                        Some(s.to_string())
                    }
                })
                .collect(),
        )
    } else {
        None
    }
}

fn update_source_in_config(existing: &str, new_path: &str) -> String {
    let mut result = String::new();
    let mut skip_until_comma_or_paren = false;

    for line in existing.lines() {
        let trimmed = line.trim();

        if skip_until_comma_or_paren {
            if trimmed.ends_with(',') || trimmed.ends_with(')') {
                skip_until_comma_or_paren = false;
            }
            continue;
        }

        if trimmed.starts_with("source:") {
            writeln!(result, "    source: Path(\"{new_path}\"),")
                .expect("writing to a String is infallible");
            if !trimmed.ends_with(',') && !trimmed.ends_with(')') {
                skip_until_comma_or_paren = true;
            }
        } else {
            result.push_str(line);
            result.push('\n');
        }
    }

    if !existing.ends_with('\n') && result.ends_with('\n') {
        result.pop();
    }

    result
}

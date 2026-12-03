//! YouTube video speed check.
//!
//! Measures how fast YouTube delivers data through the current state of
//! the bypass: on the video servers where a watch page still gives direct
//! links, otherwise on the site's player script, with a reachability check
//! of the video server (see
//! [`crate::engine::youtube_probe::measure_video_speed`]).
//!
//! An earlier version downloaded the Chrome installer from dl.google.com:
//! that host is not a video server and is not throttled, so it reported a
//! high speed even when YouTube itself did not play.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpeedtestResult {
    pub success: bool,
    pub mbps: f64,
    pub speed_mbps: f64,
    pub download_time_ms: u64,
    pub duration_ms: u64,
    pub bytes_downloaded: u64,
    pub quality_tier: String, // "ready_4k", "ready_1080p", "ready_720p", "slow"
    pub resolution_tier: String,
    pub verdict: String,
    pub message: String,
}

/// Quality the measured speed is enough for: (tier id, short label, note).
pub fn quality_for(mbps: f64) -> (&'static str, &'static str, &'static str) {
    if mbps >= 40.0 {
        ("ready_4k", "4K", "хватит для 4K 60 кадров без буферизации")
    } else if mbps >= 15.0 {
        ("ready_1080p", "1080p", "хватит для 1080p 60 кадров")
    } else if mbps >= 5.0 {
        ("ready_720p", "720p", "хватит для 720p")
    } else {
        ("slow", "медленно", "видео будет подтормаживать: провайдер режет скорость или стратегия не подходит")
    }
}

pub async fn run_youtube_speedtest() -> Result<SpeedtestResult, String> {
    use crate::engine::youtube_probe::{measure_video_speed, SpeedSource};

    let started = std::time::Instant::now();
    let sample = measure_video_speed().await?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let mbps = (sample.mbps * 10.0).round() / 10.0;
    let (tier, label, note) = quality_for(mbps);
    let message = describe(&sample, mbps, note);
    // A reachable video server is part of "it works": a fast site with a
    // silent video server still shows no video.
    let node_fine = sample.source == SpeedSource::VideoNode || sample.node.is_none() || sample.node_ok;
    Ok(SpeedtestResult {
        success: tier != "slow" && node_fine,
        mbps,
        speed_mbps: mbps,
        download_time_ms: elapsed_ms,
        duration_ms: elapsed_ms,
        bytes_downloaded: sample.bytes,
        quality_tier: tier.to_owned(),
        resolution_tier: label.to_owned(),
        verdict: message.clone(),
        message,
    })
}

/// One or two sentences on what was measured and where.
fn describe(sample: &crate::engine::youtube_probe::VideoSpeed, mbps: f64, note: &str) -> String {
    use crate::engine::youtube_probe::SpeedSource;
    match sample.source {
        SpeedSource::VideoNode => format!(
            "Сервер видео {} отдаёт {mbps} Мбит/с — {note}.",
            sample.node.as_deref().unwrap_or("YouTube")
        ),
        SpeedSource::Site => {
            let node = match (&sample.node, sample.node_ok, sample.node_ms) {
                (Some(host), true, Some(ms)) => format!(" Сервер видео {host} отвечает за {ms} мс."),
                (Some(host), _, _) => format!(
                    " Сервер видео {host} не ответил: само видео может не загрузиться."
                ),
                (None, _, _) => String::new(),
            };
            format!(
                "Сайт YouTube отдаёт {mbps} Мбит/с — {note}.{node} Скорость измерена по файлу плеера: прямых ссылок на видео YouTube больше не выдаёт."
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::quality_for;

    #[test]
    fn quality_tiers_follow_the_speed() {
        assert_eq!(quality_for(120.0).0, "ready_4k");
        assert_eq!(quality_for(40.0).0, "ready_4k");
        assert_eq!(quality_for(39.9).0, "ready_1080p");
        assert_eq!(quality_for(15.0).0, "ready_1080p");
        assert_eq!(quality_for(5.0).0, "ready_720p");
        assert_eq!(quality_for(4.9).0, "slow");
        assert_eq!(quality_for(0.0).0, "slow");
    }
}

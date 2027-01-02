use crate::model::format::{format_bytes, is_active_status, BytesDisplay};
use pdm_core::types::DownloadItem;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::time::Instant;

const WINDOW_SIZE: usize = 12;
const MIN_DT_SEC: f64 = 0.3;
const SAMPLE_MIN_INTERVAL_MS: u128 = 400;

#[derive(Debug, Clone)]
struct Sample {
    downloaded: u64,
    time_ms: u128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeedInfo {
    pub bps: u64,
}

impl SpeedInfo {
    pub fn display(&self, per_sec_suffix: &str) -> String {
        format!("{}{}", format_bytes(self.bps), per_sec_suffix)
    }

    pub fn fmt_display<'a>(&self, per_sec_suffix: &'a str) -> SpeedDisplay<'a> {
        SpeedDisplay(self.bps, per_sec_suffix)
    }
}

/// Zero-allocation `Display` wrapper for download speed (`"24.5 MB/s"`).
#[derive(Debug, Clone, Copy)]
pub struct SpeedDisplay<'a>(pub u64, pub &'a str);

impl fmt::Display for SpeedDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", BytesDisplay(self.0), self.1)
    }
}

#[derive(Debug)]
pub struct SpeedTracker {
    epoch: Instant,
    samples: HashMap<u64, VecDeque<Sample>>,
    prev_bps: HashMap<u64, u64>,
}

impl Default for SpeedTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl SpeedTracker {
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            samples: HashMap::new(),
            prev_bps: HashMap::new(),
        }
    }

    pub fn update(&mut self, items: &[DownloadItem]) {
        let now_ms = self.epoch.elapsed().as_millis();
        self.update_at(items, now_ms);
    }

    /// O(1) incremental update for a single download progress/phase tick (avoids scanning all N items).
    pub fn update_one(&mut self, item: &DownloadItem) {
        let now_ms = self.epoch.elapsed().as_millis();
        self.update_one_at(item, now_ms);
    }

    pub fn update_one_at(&mut self, item: &DownloadItem, now_ms: u128) {
        if !is_active_status(&item.status) {
            self.samples.remove(&item.id);
            self.prev_bps.remove(&item.id);
            return;
        }
        let q = self.samples.entry(item.id).or_default();
        match q.back_mut() {
            Some(last) if last.time_ms == now_ms => {
                // Burst updates landing in the same millisecond update the latest sample
                // in place instead of evicting older samples from the sliding window.
                last.downloaded = item.downloaded;
            }
            Some(last)
                if item.downloaded == last.downloaded
                    && now_ms.saturating_sub(last.time_ms) < SAMPLE_MIN_INTERVAL_MS => {}
            _ => {
                q.push_back(Sample {
                    downloaded: item.downloaded,
                    time_ms: now_ms,
                });
                while q.len() > WINDOW_SIZE {
                    q.pop_front();
                }
            }
        }
        let prev = self.prev_bps.get(&item.id).copied();
        if let Some(bps) = compute_bps(q, prev) {
            if bps > 0 {
                self.prev_bps.insert(item.id, bps);
            } else {
                self.prev_bps.remove(&item.id);
            }
        } else {
            self.prev_bps.remove(&item.id);
        }
    }

    pub fn remove(&mut self, id: u64) {
        self.samples.remove(&id);
        self.prev_bps.remove(&id);
    }

    pub fn update_at(&mut self, items: &[DownloadItem], now_ms: u128) {
        let mut live_ids = HashSet::new();
        for item in items {
            if is_active_status(&item.status) {
                live_ids.insert(item.id);
            }
            self.update_one_at(item, now_ms);
        }
        self.samples.retain(|id, _| live_ids.contains(id));
        self.prev_bps.retain(|id, _| live_ids.contains(id));
    }

    pub fn has_tracked(&self) -> bool {
        !self.samples.is_empty()
    }

    /// Returns `true` only while at least one tracked download has a non-zero displayed speed
    /// or fresh byte delta that a 1s decay tick could still change. Once stalled/connecting
    /// downloads decay to `—`, returns `false` so the UI stops scheduling 1Hz idle repaints.
    pub fn has_pending_decay(&self) -> bool {
        !self.prev_bps.is_empty()
            || self.samples.values().any(|q| {
                q.front()
                    .zip(q.back())
                    .is_some_and(|(first, last)| first.downloaded != last.downloaded)
            })
    }

    /// Per-download variant of [`Self::has_pending_decay`] for the Details window.
    pub fn has_pending_decay_for(&self, id: u64) -> bool {
        self.prev_bps.get(&id).is_some_and(|&bps| bps > 0)
            || self.samples.get(&id).is_some_and(|q| {
                q.front()
                    .zip(q.back())
                    .is_some_and(|(first, last)| first.downloaded != last.downloaded)
            })
    }

    pub fn tick_decay(&mut self) {
        let now_ms = self.epoch.elapsed().as_millis();
        self.tick_decay_at(now_ms);
    }

    pub fn tick_decay_at(&mut self, now_ms: u128) {
        for (&id, q) in &mut self.samples {
            if let Some(last) = q.back().cloned() {
                if now_ms.saturating_sub(last.time_ms) >= SAMPLE_MIN_INTERVAL_MS {
                    q.push_back(Sample {
                        downloaded: last.downloaded,
                        time_ms: now_ms,
                    });
                    while q.len() > WINDOW_SIZE {
                        q.pop_front();
                    }
                }
            }
            let prev = self.prev_bps.get(&id).copied();
            let stalled = q
                .back()
                .zip(q.front())
                .is_none_or(|(last, first)| last.downloaded == first.downloaded);
            let next_bps = if stalled {
                prev.map(|p| (p as f64 * 0.85).round() as u64)
            } else {
                compute_bps(q, prev)
            };
            match next_bps {
                Some(bps) if bps > 1024 => {
                    self.prev_bps.insert(id, bps);
                }
                _ => {
                    self.prev_bps.remove(&id);
                }
            }
        }
    }

    pub fn speed(&self, id: u64) -> Option<SpeedInfo> {
        self.prev_bps
            .get(&id)
            .copied()
            .filter(|&bps| bps > 0)
            .map(|bps| SpeedInfo { bps })
    }

    /// Aggregate speed across all tracked active downloads in O(active).
    pub fn total_bps(&self) -> u64 {
        self.prev_bps
            .values()
            .fold(0u64, |acc, &bps| acc.saturating_add(bps))
    }
}

fn compute_bps(samples: &VecDeque<Sample>, prev_bps: Option<u64>) -> Option<u64> {
    if samples.len() < 2 {
        return None;
    }
    let first = samples.front()?;
    let last = samples.back()?;
    let dt = (last.time_ms.saturating_sub(first.time_ms) as f64) / 1000.0;
    let d_bytes = last.downloaded.saturating_sub(first.downloaded);
    if dt < MIN_DT_SEC || d_bytes == 0 {
        return prev_bps
            .filter(|&p| p > 0)
            .map(|p| (p as f64 * 0.92).round() as u64);
    }
    let raw = (d_bytes as f64 / dt).round() as u64;
    Some(match prev_bps {
        Some(p) if p > 0 => ((p as f64 * 0.5) + (raw as f64 * 0.5)).round() as u64,
        _ => raw,
    })
}

/// Zero-allocation `Display` wrapper for ETA durations with clean boundary rounding.
#[derive(Debug, Clone, Copy)]
pub struct EtaDisplay(pub f64);

impl fmt::Display for EtaDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seconds = self.0;
        if !seconds.is_finite() || seconds <= 0.0 {
            return f.write_str("—");
        }
        let total = seconds.round() as u64;
        if total == 0 {
            return f.write_str("< 1s");
        }
        if total < 60 {
            write!(f, "{total}s")
        } else if total < 3600 {
            let m = total / 60;
            let s = total % 60;
            write!(f, "{m}m {s}s")
        } else if total < 86_400 {
            let h = total / 3600;
            let m = (total % 3600) / 60;
            write!(f, "{h}h {m}m")
        } else {
            let d = total / 86_400;
            let h = (total % 86_400) / 3600;
            write!(f, "{d}d {h}h")
        }
    }
}

pub fn format_eta(seconds: f64) -> String {
    EtaDisplay(seconds).to_string()
}

pub fn eta_display(item: &DownloadItem, bps: u64) -> EtaDisplay {
    if bps == 0 || item.total_size == 0 || item.downloaded >= item.total_size {
        return EtaDisplay(0.0);
    }
    let remaining = item.total_size - item.downloaded;
    EtaDisplay(remaining as f64 / bps as f64)
}

pub fn compute_eta(item: &DownloadItem, bps: u64) -> String {
    eta_display(item, bps).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdm_core::types::DownloadStatus;

    #[test]
    fn speed_tracker_computes_ema_and_eta() {
        let mut tracker = SpeedTracker::new();
        let mut item = DownloadItem {
            id: 1,
            total_size: 10 * 1024 * 1024,
            downloaded: 0,
            status: DownloadStatus::Downloading,
            ..Default::default()
        };
        tracker.update_at(&[item.clone()], 0);
        assert!(tracker.speed(1).is_none());

        item.downloaded = 1024 * 1024;
        tracker.update_at(&[item.clone()], 1000);
        let s = tracker.speed(1).expect("expected speed");
        assert_eq!(s.bps, 1024 * 1024);
        assert_eq!(compute_eta(&item, s.bps), "9s");

        item.status = DownloadStatus::Paused;
        tracker.update_at(&[item], 2000);
        assert!(tracker.speed(1).is_none());
    }

    #[test]
    fn format_eta_buckets() {
        assert_eq!(format_eta(0.0), "—");
        assert_eq!(format_eta(0.2), "< 1s");
        assert_eq!(format_eta(45.0), "45s");
        assert_eq!(format_eta(59.7), "1m 0s");
        assert_eq!(format_eta(119.8), "2m 0s");
        assert_eq!(format_eta(125.0), "2m 5s");
        assert_eq!(format_eta(3599.8), "1h 0m");
        assert_eq!(format_eta(3665.0), "1h 1m");
        assert_eq!(format_eta(90_000.0), "1d 1h");
    }

    #[test]
    fn stalled_download_decays_to_none_over_ticks() {
        let mut tracker = SpeedTracker::new();
        let mut item = DownloadItem {
            id: 1,
            total_size: 10 * 1024 * 1024,
            downloaded: 0,
            status: DownloadStatus::Downloading,
            ..Default::default()
        };
        tracker.update_at(&[item.clone()], 0);
        item.downloaded = 200 * 1024;
        tracker.update_at(&[item], 1000);
        let initial = tracker.speed(1).expect("initial speed").bps;
        assert!(initial > 0);

        // Advance time with no new progress events
        for step in 2..=80u128 {
            tracker.tick_decay_at(step * 1000);
        }
        assert!(
            tracker.speed(1).is_none(),
            "stalled download speed should decay to None, got {:?}",
            tracker.speed(1)
        );
    }

    #[test]
    fn update_one_tracks_item_without_touching_peers() {
        let mut tracker = SpeedTracker::new();
        let mut item1 = DownloadItem {
            id: 1,
            total_size: 10 * 1024 * 1024,
            downloaded: 0,
            status: DownloadStatus::Downloading,
            ..Default::default()
        };
        let mut item2 = DownloadItem {
            id: 2,
            total_size: 10 * 1024 * 1024,
            downloaded: 0,
            status: DownloadStatus::Downloading,
            ..Default::default()
        };
        tracker.update_one_at(&item1, 0);
        tracker.update_one_at(&item2, 0);

        item1.downloaded = 2 * 1024 * 1024;
        tracker.update_one_at(&item1, 1000);
        assert_eq!(tracker.speed(1).unwrap().bps, 2 * 1024 * 1024);
        assert!(tracker.speed(2).is_none());

        item2.downloaded = 512 * 1024;
        tracker.update_one_at(&item2, 1000);
        assert_eq!(tracker.speed(1).unwrap().bps, 2 * 1024 * 1024);
        assert_eq!(tracker.speed(2).unwrap().bps, 512 * 1024);
        assert_eq!(tracker.total_bps(), 2 * 1024 * 1024 + 512 * 1024);

        // Pausing item1 removes only item1; item2 remains intact
        item1.status = DownloadStatus::Paused;
        tracker.update_one_at(&item1, 1500);
        assert!(tracker.speed(1).is_none());
        assert_eq!(tracker.speed(2).unwrap().bps, 512 * 1024);

        tracker.remove(2);
        assert!(tracker.speed(2).is_none());
    }

    #[test]
    fn pending_decay_stops_after_stalled_download_decays_and_same_ms_updates_in_place() {
        let mut tracker = SpeedTracker::new();
        let mut item = DownloadItem {
            id: 1,
            total_size: 10 * 1024 * 1024,
            downloaded: 0,
            status: DownloadStatus::Connecting,
            ..Default::default()
        };
        tracker.update_one_at(&item, 0);
        // Connecting with 0 bytes transferred has no pending decay -> 0% idle CPU.
        assert!(!tracker.has_pending_decay());
        assert!(!tracker.has_pending_decay_for(1));

        // Multiple updates within the exact same millisecond update in place without evicting t=0.
        item.status = DownloadStatus::Downloading;
        for step in 1..=20u64 {
            item.downloaded = step * 50 * 1024;
            tracker.update_one_at(&item, 1000);
        }
        assert_eq!(
            tracker.samples.get(&1).map(VecDeque::len),
            Some(2),
            "same-ms burst must update latest sample in place without evicting t=0"
        );
        let burst_bps = tracker.speed(1).unwrap().bps;
        assert!(
            burst_bps >= 950_000 && burst_bps <= 1_024_000,
            "expected ~1000 KB/s EMA after 20 same-ms steps, got {burst_bps}"
        );
        assert!(tracker.has_pending_decay());
        assert!(tracker.has_pending_decay_for(1));

        // After stalling long enough, speed decays to None and pending_decay becomes false.
        for step in 2..=90u128 {
            tracker.tick_decay_at(step * 1000);
        }
        assert!(tracker.speed(1).is_none());
        assert!(!tracker.has_pending_decay());
        assert!(!tracker.has_pending_decay_for(1));
    }
}

//! Pure-Rust bounded media container & codec metadata prober (MP4/MOV/M4V/M4A,
//! WAV PCM + 64-bar amplitude waveform, FLAC, MP3, OGG/Opus, WebM/MKV, AVI).
//!
//! Never buffers entire media files into RAM: reads only bounded container
//! header/footer windows and sampled PCM frames.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use vibex_core::{MEDIA_WAVEFORM_BARS, MediaContainerFormat, MediaMetadataProbe};

pub fn probe_media_file(
    path: &Path,
    format: MediaContainerFormat,
    file_size: u64,
) -> MediaMetadataProbe {
    let Ok(mut file) = File::open(path) else {
        return MediaMetadataProbe::default();
    };
    let mut probe = match format {
        MediaContainerFormat::Wav => probe_wav(&mut file, file_size),
        MediaContainerFormat::Flac => probe_flac(&mut file, file_size),
        MediaContainerFormat::Mp4
        | MediaContainerFormat::Mov
        | MediaContainerFormat::M4v
        | MediaContainerFormat::M4a => probe_iso_bmff(&mut file, file_size),
        MediaContainerFormat::Mp3 => probe_mp3(&mut file, file_size),
        MediaContainerFormat::Ogg | MediaContainerFormat::Opus => probe_ogg(&mut file, file_size),
        MediaContainerFormat::Webm | MediaContainerFormat::Mkv => probe_ebml(&mut file, file_size),
        MediaContainerFormat::Avi => probe_avi(&mut file, file_size),
        MediaContainerFormat::Aac => MediaMetadataProbe {
            audio_codec: Some("AAC".to_string()),
            ..MediaMetadataProbe::default()
        },
    };
    if probe.bitrate_kbps.is_none()
        && let Some(dur) = probe.duration_secs
        && dur > 0.1
        && file_size > 0
    {
        let kbps = ((file_size as f64 * 8.0) / (dur * 1000.0)).round();
        if kbps.is_finite() && kbps > 0.0 && kbps < 1_000_000.0 {
            probe.bitrate_kbps = Some(kbps as u32);
        }
    }
    probe
}

fn read_exact_at(file: &mut File, offset: u64, buf: &mut [u8]) -> bool {
    file.seek(SeekFrom::Start(offset)).is_ok() && file.read_exact(buf).is_ok()
}

fn probe_wav(file: &mut File, file_size: u64) -> MediaMetadataProbe {
    let mut probe = MediaMetadataProbe {
        audio_codec: Some("PCM".to_string()),
        ..MediaMetadataProbe::default()
    };
    let mut riff = [0u8; 12];
    if !read_exact_at(file, 0, &mut riff) || &riff[0..4] != b"RIFF" || &riff[8..12] != b"WAVE" {
        return probe;
    }

    let mut pos = 12u64;
    let mut audio_format = 1u16;
    let mut bits_per_sample = 16u16;
    let mut byte_rate = 0u32;
    let mut data_offset = 0u64;
    let mut data_len = 0u64;

    for _ in 0..64 {
        if pos + 8 > file_size {
            break;
        }
        let mut hdr = [0u8; 8];
        if !read_exact_at(file, pos, &mut hdr) {
            break;
        }
        let chunk_id = &hdr[0..4];
        let chunk_size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as u64;
        let payload_start = pos + 8;

        if chunk_id == b"fmt " && chunk_size >= 16 {
            let mut fmt = [0u8; 16];
            if read_exact_at(file, payload_start, &mut fmt) {
                audio_format = u16::from_le_bytes([fmt[0], fmt[1]]);
                let channels = u16::from_le_bytes([fmt[2], fmt[3]]);
                let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
                byte_rate = u32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]);
                bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
                if channels > 0 {
                    probe.channels = Some(channels);
                }
                if sample_rate > 0 {
                    probe.sample_rate_hz = Some(sample_rate);
                }
                probe.audio_codec = Some(match audio_format {
                    1 => format!("PCM {bits_per_sample}-bit"),
                    3 => format!("IEEE Float {bits_per_sample}-bit"),
                    _ => format!("WAV (0x{audio_format:04x})"),
                });
            }
        } else if chunk_id == b"data" {
            data_offset = payload_start;
            data_len = chunk_size.min(file_size.saturating_sub(payload_start));
        }

        let padded = chunk_size + (chunk_size & 1);
        pos = payload_start.saturating_add(padded);
    }

    if byte_rate > 0 && data_len > 0 {
        probe.duration_secs = Some(data_len as f64 / byte_rate as f64);
        probe.bitrate_kbps = Some((byte_rate.saturating_mul(8)) / 1000);
    }

    if data_len > 0 && (audio_format == 1 || audio_format == 3) {
        let channels = probe.channels.unwrap_or(1).max(1) as usize;
        let bytes_per_sample = (bits_per_sample / 8).max(1) as usize;
        let frame_bytes = channels.saturating_mul(bytes_per_sample);
        if frame_bytes > 0 {
            probe.waveform_peaks = extract_pcm_waveform_peaks(
                file,
                data_offset,
                data_len,
                audio_format,
                bits_per_sample,
                frame_bytes,
                MEDIA_WAVEFORM_BARS,
            );
        }
    }

    probe
}

fn extract_pcm_waveform_peaks(
    file: &mut File,
    data_offset: u64,
    data_len: u64,
    audio_format: u16,
    bits_per_sample: u16,
    frame_bytes: usize,
    bars: usize,
) -> Vec<u8> {
    let total_frames = (data_len as usize) / frame_bytes;
    if total_frames == 0 || bars == 0 {
        return Vec::new();
    }
    let frames_per_bar = (total_frames / bars).max(1);
    let sample_window_frames = frames_per_bar.min(512);
    let mut buf = vec![0u8; sample_window_frames * frame_bytes];
    let mut peaks = Vec::with_capacity(bars);

    for bar in 0..bars {
        let start_frame = (bar * total_frames) / bars;
        let offset = data_offset + (start_frame * frame_bytes) as u64;
        let avail_bytes = data_offset.saturating_add(data_len).saturating_sub(offset) as usize;
        let to_read = buf.len().min(avail_bytes);
        if to_read < frame_bytes {
            peaks.push(4);
            continue;
        }
        if !read_exact_at(file, offset, &mut buf[..to_read]) {
            peaks.push(4);
            continue;
        }
        let mut max_amp = 0.0_f32;
        for frame in buf[..to_read].chunks_exact(frame_bytes) {
            let amp = match (audio_format, bits_per_sample) {
                (1, 8) => ((frame[0] as i16 - 128).abs() as f32) / 128.0,
                (1, 16) if frame.len() >= 2 => {
                    let s = i16::from_le_bytes([frame[0], frame[1]]);
                    (s as i32).abs() as f32 / 32768.0
                }
                (1, 24) if frame.len() >= 3 => {
                    let raw = (frame[0] as i32)
                        | ((frame[1] as i32) << 8)
                        | (((frame[2] as i8) as i32) << 16);
                    raw.abs() as f32 / 8_388_608.0
                }
                (1, 32) if frame.len() >= 4 => {
                    let s = i32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
                    (s as i64).abs() as f32 / 2_147_483_648.0
                }
                (3, 32) if frame.len() >= 4 => {
                    let f = f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
                    if f.is_finite() { f.abs().min(1.0) } else { 0.0 }
                }
                _ => 0.0,
            };
            if amp > max_amp {
                max_amp = amp;
            }
        }
        let scaled = (max_amp.clamp(0.0, 1.0) * 100.0).round() as u8;
        peaks.push(scaled.max(4));
    }
    peaks
}

fn probe_flac(file: &mut File, _file_size: u64) -> MediaMetadataProbe {
    let mut probe = MediaMetadataProbe {
        audio_codec: Some("FLAC".to_string()),
        ..MediaMetadataProbe::default()
    };
    let mut hdr = [0u8; 42];
    if !read_exact_at(file, 0, &mut hdr) || &hdr[0..4] != b"fLaC" {
        return probe;
    }
    let block_type = hdr[4] & 0x7F;
    let block_len = ((hdr[5] as usize) << 16) | ((hdr[6] as usize) << 8) | (hdr[7] as usize);
    if block_type != 0 || block_len < 34 {
        return probe;
    }
    // STREAMINFO bytes 10..18 inside payload (hdr[18..26])
    let s = &hdr[18..26];
    let sample_rate = ((s[0] as u32) << 12) | ((s[1] as u32) << 4) | ((s[2] as u32) >> 4);
    let channels = (((s[2] >> 1) & 0x07) + 1) as u16;
    let total_samples: u64 = (((s[3] & 0x0F) as u64) << 32)
        | ((s[4] as u64) << 24)
        | ((s[5] as u64) << 16)
        | ((s[6] as u64) << 8)
        | (s[7] as u64);

    if sample_rate > 0 {
        probe.sample_rate_hz = Some(sample_rate);
        if total_samples > 0 {
            probe.duration_secs = Some(total_samples as f64 / sample_rate as f64);
        }
    }
    probe.channels = Some(channels);
    probe
}

fn probe_iso_bmff(file: &mut File, file_size: u64) -> MediaMetadataProbe {
    let mut probe = MediaMetadataProbe::default();
    let mut pos = 0u64;
    for _ in 0..64 {
        if pos + 8 > file_size {
            break;
        }
        let mut hdr = [0u8; 8];
        if !read_exact_at(file, pos, &mut hdr) {
            break;
        }
        let mut box_size = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let box_type = &hdr[4..8];
        let mut header_len = 8u64;
        if box_size == 1 {
            let mut ext = [0u8; 8];
            if !read_exact_at(file, pos + 8, &mut ext) {
                break;
            }
            box_size = u64::from_be_bytes(ext);
            header_len = 16;
        } else if box_size == 0 {
            box_size = file_size.saturating_sub(pos);
        }
        if box_size < header_len || pos + box_size > file_size {
            break;
        }
        if box_type == b"moov" {
            let payload_len = (box_size - header_len).min(2 * 1024 * 1024) as usize;
            let mut moov = vec![0u8; payload_len];
            if read_exact_at(file, pos + header_len, &mut moov) {
                parse_moov_boxes(&moov, &mut probe);
            }
            break;
        }
        pos = pos.saturating_add(box_size);
    }
    probe
}

fn parse_moov_boxes(data: &[u8], probe: &mut MediaMetadataProbe) {
    let mut offset = 0usize;
    while offset + 8 <= data.len() {
        let size = u32::from_be_bytes([
            data[offset],
            data[offset + 1],
            data[offset + 2],
            data[offset + 3],
        ]) as usize;
        if size < 8 || offset + size > data.len() {
            break;
        }
        let kind = &data[offset + 4..offset + 8];
        let body = &data[offset + 8..offset + size];
        match kind {
            b"mvhd" if body.len() >= 20 => {
                let version = body[0];
                if version == 0 && body.len() >= 20 {
                    let timescale = u32::from_be_bytes([body[12], body[13], body[14], body[15]]);
                    let duration = u32::from_be_bytes([body[16], body[17], body[18], body[19]]);
                    if timescale > 0 && duration > 0 {
                        probe.duration_secs = Some(duration as f64 / timescale as f64);
                    }
                } else if version == 1 && body.len() >= 32 {
                    let timescale = u32::from_be_bytes([body[20], body[21], body[22], body[23]]);
                    let duration = u64::from_be_bytes([
                        body[24], body[25], body[26], body[27], body[28], body[29], body[30],
                        body[31],
                    ]);
                    if timescale > 0 && duration > 0 {
                        probe.duration_secs = Some(duration as f64 / timescale as f64);
                    }
                }
            }
            b"trak" | b"mdia" | b"minf" | b"stbl" => {
                parse_moov_boxes(body, probe);
            }
            b"tkhd" => {
                let version = body.first().copied().unwrap_or(0);
                let dim_off = if version == 1 { 88 } else { 76 };
                if body.len() >= dim_off + 8 {
                    let w = u32::from_be_bytes([
                        body[dim_off],
                        body[dim_off + 1],
                        body[dim_off + 2],
                        body[dim_off + 3],
                    ]) >> 16;
                    let h = u32::from_be_bytes([
                        body[dim_off + 4],
                        body[dim_off + 5],
                        body[dim_off + 6],
                        body[dim_off + 7],
                    ]) >> 16;
                    if w > 0 && h > 0 && probe.width.is_none() {
                        probe.width = Some(w);
                        probe.height = Some(h);
                    }
                }
            }
            b"stsd" if body.len() >= 16 => {
                let entry = &body[8..];
                if entry.len() >= 8 {
                    let fourcc = &entry[4..8];
                    match fourcc {
                        b"avc1" | b"avc3" => probe.video_codec = Some("H.264 / AVC".to_string()),
                        b"hvc1" | b"hev1" => probe.video_codec = Some("H.265 / HEVC".to_string()),
                        b"vp09" => probe.video_codec = Some("VP9".to_string()),
                        b"av01" => probe.video_codec = Some("AV1".to_string()),
                        b"mp4v" => probe.video_codec = Some("MPEG-4".to_string()),
                        b"mp4a" => {
                            probe.audio_codec = Some("AAC".to_string());
                            if entry.len() >= 36 {
                                let ch = u16::from_be_bytes([entry[24], entry[25]]);
                                let sr = u16::from_be_bytes([entry[32], entry[33]]) as u32;
                                if ch > 0 {
                                    probe.channels = Some(ch);
                                }
                                if sr > 0 {
                                    probe.sample_rate_hz = Some(sr);
                                }
                            }
                        }
                        b"Opus" => probe.audio_codec = Some("Opus".to_string()),
                        b"fLaC" => probe.audio_codec = Some("FLAC".to_string()),
                        b"alac" => probe.audio_codec = Some("ALAC".to_string()),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        offset += size;
    }
}

fn probe_mp3(file: &mut File, file_size: u64) -> MediaMetadataProbe {
    let mut probe = MediaMetadataProbe {
        audio_codec: Some("MP3".to_string()),
        ..MediaMetadataProbe::default()
    };
    let mut start = 0u64;
    let mut id3 = [0u8; 10];
    if read_exact_at(file, 0, &mut id3) && &id3[0..3] == b"ID3" {
        let tag_size = (((id3[6] & 0x7F) as u64) << 21)
            | (((id3[7] & 0x7F) as u64) << 14)
            | (((id3[8] & 0x7F) as u64) << 7)
            | ((id3[9] & 0x7F) as u64);
        start = 10 + tag_size;
    }
    let scan_len = (file_size.saturating_sub(start)).min(32 * 1024) as usize;
    let mut buf = vec![0u8; scan_len];
    if scan_len < 4 || !read_exact_at(file, start, &mut buf) {
        return probe;
    }
    const BITRATES_V1_L3: [u32; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const RATES_V1: [u32; 4] = [44100, 48000, 32000, 0];

    for i in 0..buf.len().saturating_sub(4) {
        if buf[i] == 0xFF && (buf[i + 1] & 0xE0) == 0xE0 {
            let version = (buf[i + 1] >> 3) & 0x03;
            let layer = (buf[i + 1] >> 1) & 0x03;
            let br_idx = ((buf[i + 2] >> 4) & 0x0F) as usize;
            let sr_idx = ((buf[i + 2] >> 2) & 0x03) as usize;
            let ch_mode = (buf[i + 3] >> 6) & 0x03;
            if version == 3 && layer == 1 {
                let br = BITRATES_V1_L3[br_idx];
                let sr = RATES_V1[sr_idx];
                if br > 0 && sr > 0 {
                    probe.bitrate_kbps = Some(br);
                    probe.sample_rate_hz = Some(sr);
                    probe.channels = Some(if ch_mode == 3 { 1 } else { 2 });
                    let audio_bytes = file_size.saturating_sub(start + i as u64);
                    probe.duration_secs = Some((audio_bytes as f64 * 8.0) / (br as f64 * 1000.0));
                    break;
                }
            }
        }
    }
    probe
}

fn probe_ogg(file: &mut File, file_size: u64) -> MediaMetadataProbe {
    let mut probe = MediaMetadataProbe::default();
    let head_len = file_size.min(4096) as usize;
    let mut head = vec![0u8; head_len];
    if head_len >= 32 && read_exact_at(file, 0, &mut head) && &head[0..4] == b"OggS" {
        if let Some(pos) = head.windows(8).position(|w| w == b"OpusHead") {
            probe.audio_codec = Some("Opus".to_string());
            probe.sample_rate_hz = Some(48_000);
            if pos + 9 < head.len() {
                probe.channels = Some(head[pos + 9] as u16);
            }
        } else if let Some(pos) = head.windows(7).position(|w| w == b"\x01vorbis") {
            probe.audio_codec = Some("Vorbis".to_string());
            if pos + 16 <= head.len() {
                probe.channels = Some(head[pos + 11] as u16);
                let sr = u32::from_le_bytes([
                    head[pos + 12],
                    head[pos + 13],
                    head[pos + 14],
                    head[pos + 15],
                ]);
                if sr > 0 {
                    probe.sample_rate_hz = Some(sr);
                }
            }
        }
    }

    // Scan tail for last OggS page granule position to estimate duration.
    let tail_len = file_size.min(64 * 1024) as usize;
    let tail_start = file_size.saturating_sub(tail_len as u64);
    let mut tail = vec![0u8; tail_len];
    if tail_len >= 14 && read_exact_at(file, tail_start, &mut tail) {
        for i in (0..=tail.len() - 14).rev() {
            if &tail[i..i + 4] == b"OggS" {
                let granule = i64::from_le_bytes([
                    tail[i + 6],
                    tail[i + 7],
                    tail[i + 8],
                    tail[i + 9],
                    tail[i + 10],
                    tail[i + 11],
                    tail[i + 12],
                    tail[i + 13],
                ]);
                if granule > 0
                    && let Some(sr) = probe.sample_rate_hz
                    && sr > 0
                {
                    probe.duration_secs = Some(granule as f64 / sr as f64);
                    break;
                }
            }
        }
    }
    probe
}

fn probe_ebml(file: &mut File, file_size: u64) -> MediaMetadataProbe {
    let mut probe = MediaMetadataProbe::default();
    let len = file_size.min(64 * 1024) as usize;
    let mut buf = vec![0u8; len];
    if len < 16 || !read_exact_at(file, 0, &mut buf) || buf[0..4] != [0x1A, 0x45, 0xDF, 0xA3] {
        return probe;
    }
    let contains = |needle: &[u8]| buf.windows(needle.len()).any(|w| w == needle);
    if contains(b"V_VP9") {
        probe.video_codec = Some("VP9".to_string());
    } else if contains(b"V_VP8") {
        probe.video_codec = Some("VP8".to_string());
    } else if contains(b"V_AV1") {
        probe.video_codec = Some("AV1".to_string());
    } else if contains(b"V_MPEG4/ISO/AVC") {
        probe.video_codec = Some("H.264 / AVC".to_string());
    } else if contains(b"V_MPEGH/ISO/HEVC") {
        probe.video_codec = Some("H.265 / HEVC".to_string());
    }
    if contains(b"A_OPUS") {
        probe.audio_codec = Some("Opus".to_string());
    } else if contains(b"A_VORBIS") {
        probe.audio_codec = Some("Vorbis".to_string());
    } else if contains(b"A_AAC") {
        probe.audio_codec = Some("AAC".to_string());
    }
    probe
}

fn probe_avi(file: &mut File, file_size: u64) -> MediaMetadataProbe {
    let mut probe = MediaMetadataProbe::default();
    let len = file_size.min(4096) as usize;
    let mut buf = vec![0u8; len];
    if len < 64
        || !read_exact_at(file, 0, &mut buf)
        || &buf[0..4] != b"RIFF"
        || &buf[8..12] != b"AVI "
    {
        return probe;
    }
    if let Some(pos) = buf.windows(4).position(|w| w == b"avih")
        && pos + 8 + 40 <= buf.len()
    {
        let body = &buf[pos + 8..];
        let usec_per_frame = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
        let total_frames = u32::from_le_bytes([body[16], body[17], body[18], body[19]]);
        let width = u32::from_le_bytes([body[32], body[33], body[34], body[35]]);
        let height = u32::from_le_bytes([body[36], body[37], body[38], body[39]]);
        if width > 0 && height > 0 {
            probe.width = Some(width);
            probe.height = Some(height);
        }
        if usec_per_frame > 0 && total_frames > 0 {
            probe.duration_secs = Some((usec_per_frame as f64 * total_frames as f64) / 1_000_000.0);
        }
    }
    probe
}

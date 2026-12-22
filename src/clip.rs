use crate::Frame;
use anyhow::{anyhow, bail, Result};
use std::{io::Cursor, sync::Arc};
use symphonia::core::{
    audio::{Audio, GenericAudioBufferRef},
    io::MediaSourceStream,
};

struct ClipInner {
    frames: Vec<Frame>,
    sample_rate: u32,
}
pub struct AudioClip(Arc<ClipInner>);
impl Clone for AudioClip {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl AudioClip {
    pub fn from_raw(frames: Vec<Frame>, sample_rate: u32) -> Self {
        Self(Arc::new(ClipInner {
            frames,
            sample_rate,
        }))
    }

    pub fn decode(data: Vec<u8>) -> Result<(Vec<Frame>, u32)> {
        fn push_planar(frames: &mut Vec<Frame>, left: &[f32], right: Option<&[f32]>) {
            frames.reserve(left.len());
            match right {
                Some(right) => frames.extend(
                    left.iter()
                        .zip(right.iter())
                        .map(|(&left, &right)| Frame(left, right)),
                ),
                None => frames.extend(left.iter().map(|&it| Frame(it, it))),
            }
        }

        fn load_frames_from_buffer(
            frames: &mut Vec<Frame>,
            buffer: GenericAudioBufferRef,
            planar: &mut Vec<Vec<f32>>,
        ) {
            if let GenericAudioBufferRef::F32(buf) = buffer {
                match buf.num_planes() {
                    0 => {}
                    1 => {
                        if let Some(ch) = buf.plane(0) {
                            push_planar(frames, ch, None);
                        }
                    }
                    _ => {
                        if let Some((left, right)) = buf.plane_pair(0, 1) {
                            push_planar(frames, left, Some(right));
                        }
                    }
                }
                return;
            }

            buffer.copy_to_vecs_planar(planar);
            match planar.as_slice() {
                [] => {}
                [ch] => push_planar(frames, ch, None),
                [left, right, ..] => push_planar(frames, left, Some(right)),
            }
        }

        let codecs = symphonia::default::get_codecs();
        let probe = symphonia::default::get_probe();
        let mss = MediaSourceStream::new(Box::new(Cursor::new(data)), Default::default());
        let mut format_reader = probe.probe(
            &Default::default(),
            mss,
            Default::default(),
            Default::default(),
        )?;
        let track = format_reader
            .default_track(symphonia::core::formats::TrackType::Audio)
            .ok_or_else(|| anyhow!("default track not found"))?;
        let track_id = track.id;
        let codec_params = track
            .codec_params
            .as_ref()
            .ok_or_else(|| anyhow!("default track has no codec params"))?
            .audio()
            .ok_or_else(|| anyhow!("default track is not audio"))?;
        let sample_rate = codec_params
            .sample_rate
            .ok_or_else(|| anyhow!("unknown sample rate"))?;
        let mut decoder = codecs.make_audio_decoder(codec_params, &Default::default())?;
        let mut frames = Vec::new();
        let mut planar = Vec::new();
        loop {
            match format_reader.next_packet() {
                Ok(Some(packet)) => {
                    if packet.track_id != track_id {
                        continue;
                    }
                    let buffer = match decoder.decode(&packet) {
                        Ok(buffer) => buffer,
                        Err(symphonia::core::errors::Error::DecodeError(s))
                            if s.contains("invalid main_data offset") =>
                        {
                            // https://github.com/pdeljanov/Symphonia/issues/146
                            continue;
                        }
                        Err(err) => return Err(err.into()),
                    };
                    load_frames_from_buffer(&mut frames, buffer, &mut planar);
                }
                Ok(None) => break,
                Err(symphonia::core::errors::Error::IoError(error))
                    if error.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(error) => bail!(error),
            }
        }
        Ok((frames, sample_rate))
    }

    #[inline]
    pub fn new(data: Vec<u8>) -> Result<Self> {
        let (frames, sample_rate) = Self::decode(data)?;
        Ok(Self::from_raw(frames, sample_rate))
    }

    pub fn sample(&self, position: f64) -> Option<Frame> {
        let position = position * self.0.sample_rate as f64;
        let actual_index = position as usize;
        if let Some(frame) = self.0.frames.get(actual_index) {
            let next_frame = self.0.frames.get(actual_index + 1).unwrap_or(frame);
            Some(frame.interpolate(next_frame, (position - actual_index as f64) as f32))
        } else {
            None
        }
    }

    #[inline(always)]
    pub fn frames(&self) -> &[Frame] {
        &self.0.frames
    }

    #[inline(always)]
    pub fn sample_rate(&self) -> u32 {
        self.0.sample_rate
    }

    #[inline(always)]
    pub fn frame_count(&self) -> usize {
        self.0.frames.len()
    }

    pub fn length(&self) -> f64 {
        self.frame_count() as f64 / self.sample_rate() as f64
    }
}

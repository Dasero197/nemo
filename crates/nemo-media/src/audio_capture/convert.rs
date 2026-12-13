//! Conversion des échantillons CPAL en PCM16 et écriture dans la file SPSC (côté callback).

use super::*;

pub(super) fn enqueue_cpal_data(
    data: &Data,
    expected_format: SampleFormat,
    channels: usize,
    producer: &mut Producer<i16>,
) -> Result<(), &'static str> {
    if data.sample_format() != expected_format || channels == 0 {
        return Err("malformed_callback");
    }

    macro_rules! enqueue_as {
        ($sample:ty, $convert:expr) => {{
            match data.as_slice::<$sample>() {
                Some(samples) => push_converted(samples, channels, producer, $convert),
                None => Err("malformed_callback"),
            }
        }};
    }

    match expected_format {
        SampleFormat::F32 => enqueue_as!(f32, f32_to_pcm16),
        SampleFormat::F64 => enqueue_as!(f64, f64_to_pcm16),
        SampleFormat::I8 => enqueue_as!(i8, i8_to_pcm16),
        SampleFormat::I16 => enqueue_as!(i16, |value: i16| value),
        SampleFormat::I24 => enqueue_as!(cpal::I24, i24_to_pcm16),
        SampleFormat::I32 => enqueue_as!(i32, i32_to_pcm16),
        SampleFormat::I64 => enqueue_as!(i64, i64_to_pcm16),
        SampleFormat::U8 => enqueue_as!(u8, u8_to_pcm16),
        SampleFormat::U16 => enqueue_as!(u16, u16_to_pcm16),
        SampleFormat::U24 => enqueue_as!(cpal::U24, u24_to_pcm16),
        SampleFormat::U32 => enqueue_as!(u32, u32_to_pcm16),
        SampleFormat::U64 => enqueue_as!(u64, u64_to_pcm16),
        _ => Err("malformed_callback"),
    }
}

#[allow(clippy::manual_is_multiple_of)]
pub(super) fn push_converted<T, F>(
    samples: &[T],
    channels: usize,
    producer: &mut Producer<i16>,
    convert: F,
) -> Result<(), &'static str>
where
    F: Fn(T) -> i16,
    T: Copy,
{
    if samples.len() % channels != 0 {
        return Err("malformed_callback");
    }

    // Buffer fixe sur la pile : aucune allocation dans le callback audio.
    let mut frame_buffer = [0_i16; MAX_CHANNELS];
    for frame in samples.chunks_exact(channels) {
        for (destination, source) in frame_buffer.iter_mut().zip(frame.iter().copied()) {
            *destination = convert(source);
        }
        if producer.push_entire_slice(&frame_buffer[..channels]).is_err() {
            return Err("queue_full");
        }
    }
    Ok(())
}

pub(super) fn f32_to_pcm16(value: f32) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    if value <= -1.0 {
        i16::MIN
    } else {
        (value.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16
    }
}

pub(super) fn f64_to_pcm16(value: f64) -> i16 {
    if !value.is_finite() {
        return 0;
    }
    if value <= -1.0 {
        i16::MIN
    } else {
        (value.clamp(-1.0, 1.0) * f64::from(i16::MAX)).round() as i16
    }
}

pub(super) fn i8_to_pcm16(value: i8) -> i16 {
    i16::from(value) << 8
}
pub(super) fn u8_to_pcm16(value: u8) -> i16 {
    (i16::from(value) - 128) << 8
}
pub(super) fn u16_to_pcm16(value: u16) -> i16 {
    (i32::from(value) - 32_768) as i16
}
pub(super) fn i24_to_pcm16(value: cpal::I24) -> i16 {
    (value.inner() >> 8) as i16
}
pub(super) fn u24_to_pcm16(value: cpal::U24) -> i16 {
    ((value.inner() - 8_388_608) >> 8) as i16
}
pub(super) fn i32_to_pcm16(value: i32) -> i16 {
    (value >> 16) as i16
}
pub(super) fn u32_to_pcm16(value: u32) -> i16 {
    ((i64::from(value) - 2_147_483_648) >> 16) as i16
}
pub(super) fn i64_to_pcm16(value: i64) -> i16 {
    (value >> 48) as i16
}
pub(super) fn u64_to_pcm16(value: u64) -> i16 {
    (((value as i128) - (1_i128 << 63)) >> 48) as i16
}

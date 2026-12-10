//! gzip / deflate for `CompressionStream` and `DecompressionStream`.
//!
//! The streams in `bootstrap/streams.js` collect their chunks and call these
//! once at the end: `__blitz_compress(format, buffer)` and
//! `__blitz_decompress(format, buffer)`, with `format` one of `"gzip"`,
//! `"deflate"` (zlib) and `"deflate-raw"`, an `ArrayBuffer` in and out.

use std::io::{Read, Write};

use boa_engine::object::builtins::{AlignedVec, JsArrayBuffer};
use boa_engine::{Context, JsNativeError, JsResult, JsValue};
use flate2::Compression;

/// Decompressed output larger than this is refused: a few kilobytes of
/// gzip can expand to gigabytes (a "zip bomb").
const MAX_OUTPUT: u64 = 256 << 20;

fn args(args: &[JsValue], context: &mut Context) -> JsResult<(String, Vec<u8>)> {
    let format = args.first().cloned().unwrap_or_default().to_string(context)?.to_std_string_lossy();
    let buffer = args
        .get(1)
        .and_then(JsValue::as_object)
        .ok_or_else(|| JsNativeError::typ().with_message("expected an ArrayBuffer"))?;
    let buffer = JsArrayBuffer::from_object(buffer.clone())?;
    let bytes = buffer.data().map(|data| data.to_vec()).unwrap_or_default();
    Ok((format, bytes))
}

fn unsupported(format: &str) -> boa_engine::JsError {
    JsNativeError::typ()
        .with_message(format!("Unsupported compression format: '{format}'"))
        .into()
}

fn buffer(bytes: &[u8], context: &mut Context) -> JsResult<JsValue> {
    Ok(JsArrayBuffer::from_byte_block(AlignedVec::from_slice(0, bytes), context)?.into())
}

pub(super) fn compress(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (format, input) = args(arguments, context)?;
    let level = Compression::default();
    let output = match format.as_str() {
        "gzip" => {
            let mut encoder = flate2::write::GzEncoder::new(Vec::new(), level);
            encoder.write_all(&input).and_then(|()| encoder.finish())
        }
        "deflate" => {
            let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), level);
            encoder.write_all(&input).and_then(|()| encoder.finish())
        }
        "deflate-raw" => {
            let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), level);
            encoder.write_all(&input).and_then(|()| encoder.finish())
        }
        other => return Err(unsupported(other)),
    }
    .map_err(|error| JsNativeError::typ().with_message(error.to_string()))?;
    buffer(&output, context)
}

pub(super) fn decompress(_: &JsValue, arguments: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (format, input) = args(arguments, context)?;
    let reader: Box<dyn Read> = match format.as_str() {
        "gzip" => Box::new(flate2::read::MultiGzDecoder::new(input.as_slice())),
        "deflate" => Box::new(flate2::read::ZlibDecoder::new(input.as_slice())),
        "deflate-raw" => Box::new(flate2::read::DeflateDecoder::new(input.as_slice())),
        other => return Err(unsupported(other)),
    };
    let mut output = Vec::new();
    reader
        .take(MAX_OUTPUT + 1)
        .read_to_end(&mut output)
        .map_err(|_| JsNativeError::typ().with_message("The compressed data was not valid"))?;
    if output.len() as u64 > MAX_OUTPUT {
        return Err(JsNativeError::range()
            .with_message("Decompressed data is too large")
            .into());
    }
    buffer(&output, context)
}

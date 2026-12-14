//! IMA and Microsoft ADPCM as stored in WAV files. Both pack audio into blocks
//! that decode on their own, at 4 bits per sample.

pub mod decoder;
pub mod encoder;
pub mod format;
mod ima;
mod ms;

pub use decoder::AdpcmDecoder;
pub use encoder::AdpcmEncoder;
pub use format::{AdpcmFormat, BlockLayout};
pub use ms::COEFFICIENTS as MS_COEFFICIENTS;

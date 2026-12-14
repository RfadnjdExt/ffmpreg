pub mod adpcm;
pub mod pcm;
pub mod raw;

use adpcm::AdpcmFormat;
use pcm::PcmFormat;

/// The canonical name of an audio codec that can be decoded and encoded, or
/// `None` if `id` is not one.
pub fn audio_codec(id: &str) -> Option<&'static str> {
	PcmFormat::from_codec_id(id)
		.map(PcmFormat::codec_id)
		.or_else(|| AdpcmFormat::from_codec_id(id).map(AdpcmFormat::codec_id))
}

/// Every name `audio_codec` can return.
pub fn audio_codec_ids() -> impl Iterator<Item = &'static str> {
	PcmFormat::ALL
		.into_iter()
		.map(PcmFormat::codec_id)
		.chain(AdpcmFormat::ALL.into_iter().map(AdpcmFormat::codec_id))
}

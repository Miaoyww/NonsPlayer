//! Thin re-export of the unified cross-platform `crate::lyrics::parser` engine.

#[allow(unused_imports)]
pub(crate) use crate::lyrics::parser::{
    convert, parse, parse_prepared, valid_ttml, ConversionError, ConvertStage, GeneratedTtml,
    LyricCue, LyricTiming, ParsedLyricLine, ParsedLyricWord, ParsedLyrics, PreparedLyrics,
};

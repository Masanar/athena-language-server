//! Conversions between LSP positions and URIs and the offsets and paths of the analysis.

use std::path::PathBuf;

use analysis::{line_index::LineCol, FileData, FileId, TextRange, TextSize, World};
use lsp_types::{Location, Position, Range, Url};

pub fn path(uri: &Url) -> Option<PathBuf> {
    uri.to_file_path()
        .ok()
        .map(|p| analysis::world::normalize(&p))
}

pub fn url(path: &std::path::Path) -> Option<Url> {
    Url::from_file_path(path).ok()
}

pub fn offset(file: &FileData, pos: Position) -> TextSize {
    file.line_index.offset(
        &file.text,
        LineCol {
            line: pos.line,
            col: pos.character,
        },
    )
}

pub fn position(file: &FileData, offset: TextSize) -> Position {
    let lc = file.line_index.line_col(&file.text, offset);
    Position::new(lc.line, lc.col)
}

pub fn range(file: &FileData, range: TextRange) -> Range {
    Range::new(position(file, range.start()), position(file, range.end()))
}

pub fn location(world: &World, file: FileId, r: TextRange) -> Option<Location> {
    let data = world.file(file)?;
    Some(Location::new(url(&data.path)?, range(data, r)))
}

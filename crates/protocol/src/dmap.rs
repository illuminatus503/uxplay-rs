//! Track metadata, in Apple's DMAP format.

use crate::bytes::{be32, slice};

/// Description of a track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Track {
    /// Label and value, in the order in which they arrived.
    pub fields: Vec<(&'static str, String)>,
}

impl Track {
    pub fn get(&self, label: &str) -> Option<&str> {
        let (_, value) = self.fields.iter().find(|(l, _)| *l == label)?;
        Some(value)
    }
}

impl std::fmt::Display for Track {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (label, value) in &self.fields {
            writeln!(f, "{label}: {value}")?;
        }
        Ok(())
    }
}

fn label(tag: &[u8]) -> Option<&'static str> {
    Some(match tag {
        b"minm" => "Title",
        b"asal" => "Album",
        b"asar" => "Artist",
        b"asaa" => "Album artist",
        b"ascp" => "Composer",
        b"asgn" => "Genre",
        b"ascm" => "Comment",
        b"ascn" => "Content description",
        b"asct" => "Category",
        b"asdt" => "Description",
        b"asfm" => "Format",
        b"asky" => "Keywords",
        b"aslc" => "Long Content Description",
        b"asss" => "Sort Series",
        b"assa" => "Sort Artist",
        b"assc" => "Sort Composer",
        b"assl" => "Sort Album artist",
        b"assn" => "Sort Name",
        b"assu" => "Sort Album",
        _ => return None,
    })
}

/// Reads an `mlit` item. `None` if it is malformed.
pub fn parse(data: &[u8]) -> Option<Track> {
    let len = usize::try_from(be32(data, 4)?).ok()?;
    if !data.starts_with(b"mlit") || len != data.len() - 8 {
        return None;
    }
    let mut track = Track::default();
    let mut at = 8;
    while at < data.len() {
        let tag = slice(data, at, 4)?;
        let len = usize::try_from(be32(data, at + 4)?).ok()?;
        let value = slice(data, at + 8, len)?;
        if let Some(label) = label(tag).filter(|_| !value.is_empty()) {
            let text = String::from_utf8_lossy(value).replace(['\n', '\r'], " ");
            track.fields.push((label, text));
        }
        at += 8 + len;
    }
    Some(track)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(tag: &[u8], value: &[u8]) -> Vec<u8> {
        let len = u32::try_from(value.len()).unwrap().to_be_bytes();
        [tag, &len, value].concat()
    }

    #[test]
    fn track() {
        let items = [
            item(b"minm", "Canción".as_bytes()),
            item(b"mper", &[1, 2, 3]),
            item(b"asar", b"Someone"),
        ];
        let data = item(b"mlit", &items.concat());
        let track = parse(&data).unwrap();
        assert_eq!(track.to_string(), "Title: Canción\nArtist: Someone\n");
        assert_eq!(track.get("Artist"), Some("Someone"));
        for len in 0..data.len() {
            assert_eq!(parse(&data[..len]), None);
        }
        let wrong = [item(b"minm", b"x"), b"asar\xff\xff\xff\xff".to_vec()].concat();
        assert_eq!(parse(&item(b"mlit", &wrong)), None);
    }
}

use crate::limits::Room;
use crate::object::stream::DecodeFailure;
use crate::reader::Reader;
use alloc::vec;
use alloc::vec::Vec;

// Folio: what a stream writes past `limit` bytes is a failure of its own,
// as in the other filters that expand their data.
pub(crate) fn decode(data: &[u8], room: &Room) -> Result<Vec<u8>, DecodeFailure> {
    let mut decoded = vec![];
    let result = decode_into(data, room.max, &mut decoded);
    room.write(decoded.len());
    result?;
    room.fit(decoded)
}

fn decode_into(data: &[u8], limit: usize, decoded: &mut Vec<u8>) -> Result<(), DecodeFailure> {
    let mut reader = Reader::new(data);

    loop {
        if decoded.len() > limit {
            break;
        }

        let length = reader.read_byte().ok_or(DecodeFailure::StreamDecode)?;

        match length {
            128 => break,
            0..=127 => {
                // PDFBOX-3990, just abort early if stream is invalid.
                let Some(bytes) = reader.read_bytes(length as usize + 1) else {
                    break;
                };

                decoded.extend(bytes);
            }
            _ => {
                let length = 257 - length as usize;
                decoded.extend(
                    [reader.read_byte().ok_or(DecodeFailure::StreamDecode)?].repeat(length),
                );
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::filter::run_length::decode;
    use crate::limits::Room;

    #[test]
    fn run_length() {
        let input = vec![4, 10, 11, 12, 13, 14, 253, 3, 128];
        assert_eq!(
            decode(&input, &Room::new(9)).unwrap(),
            vec![10, 11, 12, 13, 14, 3, 3, 3, 3]
        );
    }
}

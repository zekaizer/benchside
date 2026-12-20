//! The chip's serial frames: `57 AB address command length data.. sum`, where
//! `sum` is the low byte of the sum of all bytes before it.

const HEAD: [u8; 2] = [0x57, 0xAB];
/// The address a chip has unless it is configured otherwise.
const ADDRESS: u8 = 0x00;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub command: u8,
    pub data: Vec<u8>,
}

/// What [`take`] finds at the start of the received bytes.
#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    Frame(Frame),
    /// A frame whose sum is wrong.
    Damaged,
    /// More bytes are needed.
    Incomplete,
}

/// `data` is at most 255 bytes.
pub fn encode(command: u8, data: &[u8]) -> Vec<u8> {
    let length = u8::try_from(data.len()).expect("at most 255 bytes of data");
    let mut frame = Vec::with_capacity(6 + data.len());
    frame.extend(HEAD);
    frame.extend([ADDRESS, command, length]);
    frame.extend(data);
    frame.push(sum(&frame));
    frame
}

/// Remove the first frame, and what comes before it, from `received`.
pub fn take(received: &mut Vec<u8>) -> Taken {
    let Some(start) = received.windows(2).position(|w| w == HEAD) else {
        return Taken::Incomplete;
    };
    let frame = &received[start..];
    let Some(end) = frame.get(4).map(|length| 5 + usize::from(*length)) else {
        return Taken::Incomplete;
    };
    let Some(expected) = frame.get(end) else {
        return Taken::Incomplete;
    };
    let taken = if sum(&frame[..end]) == *expected {
        Taken::Frame(Frame {
            command: frame[3],
            data: frame[5..end].to_vec(),
        })
    } else {
        Taken::Damaged
    };
    received.drain(..start + end + 1);
    taken
}

fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |sum, b| sum.wrapping_add(*b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACK: [u8; 7] = [0x57, 0xAB, 0x00, 0x82, 0x01, 0x00, 0x85];

    #[test]
    fn a_frame_ends_with_its_sum() {
        // GET_INFO as the vendor's manual shows it.
        assert_eq!(encode(0x01, &[]), [0x57, 0xAB, 0x00, 0x01, 0x00, 0x03]);
        assert_eq!(encode(0x82, &[0]), ACK);
    }

    #[test]
    fn noise_before_a_frame_is_skipped() {
        let mut received = [&[0xFF, 0x00], &ACK[..], &[0x57]].concat();
        let frame = Frame {
            command: 0x82,
            data: vec![0],
        };
        assert_eq!(take(&mut received), Taken::Frame(frame));
        assert_eq!(received, [0x57], "the next frame's bytes stay");
    }

    #[test]
    fn a_frame_is_taken_once_it_is_complete() {
        for n in 0..ACK.len() {
            let mut received = ACK[..n].to_vec();
            assert_eq!(take(&mut received), Taken::Incomplete);
            assert_eq!(received, ACK[..n]);
        }
    }

    #[test]
    fn a_frame_with_a_wrong_sum_is_dropped() {
        let mut received = ACK.to_vec();
        received[6] = 0;
        assert_eq!(take(&mut received), Taken::Damaged);
        assert!(received.is_empty());
    }
}

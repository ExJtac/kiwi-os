//! The X11 byte stream from the Linux pilot program to the kernel display.
//!
//! Input: one switch byte, then the stream. The low seven bits give the size
//! of each piece the stream arrives in, zero for all at once. The high bit
//! leaves the replies unread, so the reply queue fills.
//!
//! When the replies are read, they must divide into whole X11 units: the
//! setup reply, then replies and events that each give their own length. A
//! reply with a wrong length makes the program read every later reply wrong.
use super::Class;
use crate::engine::Target;
use crate::keyboard::{Code, Key};
use crate::serial;
use crate::video::{Point, Rect};
use crate::x11::Display;
use crate::x86::{interrupts, memory};

const KEEP_REPLIES: u8 = 0x80;
/// The reply queue size in `x11.rs`. `main.rs` checks it at startup.
const QUEUE: usize = 32 * 1024;
const SETUP: [u8; 12] = [b'l', 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const ROOT: u32 = 0x100;
const WINDOW: u32 = 0x20_0001;
const CHILD: u32 = 0x20_0002;
const GRAPHICS: u32 = 0x20_0010;

pub const TARGET: Target = Target {
    name: "x11",
    covers: "X11 requests to the kernel display. Input: a Linux pilot program.",
    seeds,
    run,
    limit: 1 + 1536,
};

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn halves(values: &[u16]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

fn request(opcode: u8, detail: u8, body: &[&[u8]]) -> Vec<u8> {
    let mut bytes = vec![opcode, detail, 0, 0];
    bytes.extend_from_slice(&body.concat());
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let length = (bytes.len() / 4) as u16;
    bytes[2..4].copy_from_slice(&length.to_le_bytes());
    bytes
}

fn create(id: u32, parent: u32, bounds: [u16; 4]) -> Vec<u8> {
    // Values: background pixel, then an event mask of keys, buttons, exposure.
    request(
        1,
        24,
        &[
            &words(&[id, parent]),
            &halves(&bounds),
            &halves(&[1, 1]),
            &words(&[0x102, 0x802, 0xff_ffff, 0x8005]),
        ],
    )
}

fn seeds() -> Vec<Vec<u8>> {
    let target = words(&[CHILD, GRAPHICS]);
    let drawing = [
        SETUP.to_vec(),
        create(WINDOW, ROOT, [0, 0, 640, 260]),
        create(CHILD, WINDOW, [20, 20, 400, 200]),
        request(8, 0, &[&words(&[WINDOW])]),
        request(9, 0, &[&words(&[WINDOW])]),
        request(55, 0, &[&words(&[GRAPHICS, CHILD, 4, 0x20_4060])]),
        request(
            70,
            0,
            &[&target, &halves(&[5, 5, 100, 40, 0xfff0, 0xfff0, 900, 900])],
        ),
        request(76, 4, &[&target, &halves(&[10, 30]), b"Kiwi"]),
        request(
            74,
            0,
            &[
                &target,
                &halves(&[10, 60]),
                &[2, 3],
                b"OS",
                &[255, 0, 0, 0, 0, 1, 0, b'!'],
            ],
        ),
        request(14, 0, &[&words(&[CHILD])]),
        request(15, 0, &[&words(&[WINDOW])]),
        request(16, 0, &[&halves(&[7, 0]), b"WM_NAME"]),
        request(43, 0, &[]),
        request(3, 0, &[&words(&[CHILD])]),
    ]
    .concat();
    let changes = [
        SETUP.to_vec(),
        create(WINDOW, ROOT, [10, 10, 300, 100]),
        create(CHILD, ROOT, [0, 0, 50, 50]),
        request(
            12,
            0,
            &[
                &words(&[WINDOW]),
                &halves(&[0x0f, 0]),
                &words(&[5, 5, 200, 150]),
            ],
        ),
        request(7, 0, &[&words(&[CHILD, WINDOW]), &halves(&[4, 4])]),
        request(7, 0, &[&words(&[WINDOW, CHILD]), &halves(&[4, 4])]),
        request(8, 0, &[&words(&[WINDOW])]),
        request(8, 0, &[&words(&[CHILD])]),
        request(55, 0, &[&words(&[GRAPHICS, WINDOW, 4, 0xff_0000])]),
        request(
            59,
            0,
            &[&words(&[GRAPHICS]), &halves(&[1, 1, 0, 0, 80, 80])],
        ),
        request(61, 1, &[&words(&[WINDOW]), &halves(&[0, 0, 60, 60])]),
        request(
            62,
            0,
            &[
                &words(&[WINDOW, CHILD, GRAPHICS]),
                &halves(&[0, 0, 10, 10, 30, 30]),
            ],
        ),
        request(
            65,
            0,
            &[
                &words(&[WINDOW, GRAPHICS]),
                &halves(&[0, 0, 90, 40, 5, 0x8000]),
            ],
        ),
        request(
            66,
            0,
            &[
                &words(&[WINDOW, GRAPHICS]),
                &halves(&[0, 0, 0, 99, 7, 7, 700, 7]),
            ],
        ),
        request(84, 0, &[&words(&[0x101]), &halves(&[0xffff, 0x8000, 0, 0])]),
        request(85, 0, &[&words(&[0x101]), &halves(&[3, 0]), b"red"]),
        request(101, 0, &[&[8, 120, 0, 0]]),
        request(49, 0, &[&halves(&[4, 1]), b"*"]),
        request(47, 0, &[&words(&[GRAPHICS])]),
        request(38, 0, &[&words(&[WINDOW])]),
        request(4, 0, &[&words(&[CHILD])]),
        request(200, 0, &[]),
    ]
    .concat();
    let refused = [
        &b"B\0\0\x0b\0\0\0\0\0\0\0\0"[..],
        &create(WINDOW, ROOT, [0, 0, 9, 9]),
    ]
    .concat();
    [drawing, changes, refused]
        .iter()
        .flat_map(|stream| {
            [0, 7, KEEP_REPLIES | 64].map(|switches| [&[switches][..], stream].concat())
        })
        .collect()
}

/// Check that the bytes sent to the program are whole X11 units.
fn framed(replies: &[u8]) {
    let Some(setup) = replies.get(..8) else {
        assert!(
            replies.is_empty(),
            "the setup reply is {} bytes",
            replies.len()
        );
        return;
    };
    assert_eq!(setup[0], 1, "the setup reply does not report success");
    let mut at = 8 + 4 * usize::from(u16::from_le_bytes([setup[6], setup[7]]));
    while at < replies.len() {
        let unit = replies
            .get(at..at + 32)
            .expect("a reply or event shorter than 32 bytes");
        // Only a reply, kind 1, has more than 32 bytes.
        let more = if unit[0] == 1 {
            4 * u32::from_le_bytes(unit[4..8].try_into().unwrap()) as usize
        } else {
            0
        };
        at += 32 + more;
    }
    assert_eq!(at, replies.len(), "the replies do not end on a whole unit");
}

fn run(input: &[u8]) -> u64 {
    let mut class = Class::new();
    let Some((&switches, stream)) = input.split_first() else {
        return class.finish();
    };
    interrupts::reset(None);
    serial::script(&[], usize::MAX);
    let mut display = Display::new().expect("frames for the display");
    assert!(
        display.connect() && !display.connect(),
        "a display connects once"
    );
    let step = match usize::from(switches & !KEEP_REPLIES) {
        0 => usize::MAX,
        step => step,
    };
    let mut replies = Vec::new();
    for piece in stream.chunks(step) {
        let accepted = display.ingest(piece);
        assert_eq!(
            accepted,
            !display.broken(),
            "the result of a piece and the display state differ"
        );
        let waiting = display.output().len();
        assert!(waiting <= QUEUE, "the reply queue holds {waiting} bytes");
        assert_eq!(display.ready(), waiting != 0, "ready without a reply");
        if switches & KEEP_REPLIES == 0 {
            replies.extend_from_slice(display.output());
            display.consume(waiting);
        }
        if !accepted {
            assert!(!display.ingest(&[0; 4]), "a broken display took more input");
            break;
        }
    }
    // The desktop passes keys and clicks to whatever windows the program made.
    let frame = Rect::new(100, 100, 640, 260);
    let typed = display.key(Key {
        code: Code::Character(b'a'),
        shift: true,
        control: false,
        alt: false,
        super_key: false,
    });
    let clicked = display.click(Point::new(300, 200), frame);
    assert!(!typed || display.visible(), "a hidden display took a key");
    assert_eq!(clicked, display.visible(), "a click inside the frame");
    assert!(
        !display.click(Point::new(0, 0), frame),
        "a click outside the frame was taken"
    );
    assert!(
        display.output().len() <= QUEUE,
        "events overfilled the reply queue"
    );
    // A display that broke can stop in the middle of a reply.
    if switches & KEEP_REPLIES == 0 && !display.broken() {
        replies.extend_from_slice(display.output());
        framed(&replies);
    }
    class
        .number(u64::from(display.broken()))
        .number(u64::from(display.visible()))
        .number(u64::from(display.take_dirty()))
        .number(u64::from(typed))
        .number((replies.len() / 32).min(6) as u64)
        .number((display.output().len() / 32).min(3) as u64);
    let log = serial::output();
    class.number(u64::from(log.windows(9).any(|part| part == b"drew text")));
    // Dropping the display frees its frames and checks the guard pages.
    drop(display);
    assert_eq!(memory::reclaim(), 0, "the display left frames allocated");
    class.finish()
}

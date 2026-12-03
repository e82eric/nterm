//! The client side of the picker protocol (docs/picker-pipe.md): reach the
//! session daemon that runs this shell, open one of its pickers, give it
//! rows if it takes them, and return its result.
use serde_json::{Value, json};
use std::{io::Write, time::Duration};

/// The most one message may hold: the session daemon reads no larger
/// request (`MAX_REQUEST` in crates/nterm-daemon/src/picker.rs).
const MAX_FRAME: usize = 1024 * 1024;

/// One streamed candidate: what the picker shows and what it returns.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    pub(crate) text: String,
    pub(crate) value: String,
}

/// How a request ended.
#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Accepted(Value),
    Cancelled,
}

/// Where the rows of a picker that takes them come from.
pub(crate) type Rows = crossbeam_channel::Receiver<Item>;

const REQUEST_ID: &str = "npick";
/// The most an `items` message takes beside its rows: its type, number and
/// brackets come to 80 bytes with the largest sequence.
const ENVELOPE: usize = 96;
const MAX_BATCH_ITEMS: usize = 1024;
/// A batch is sent once it is this large, well inside one message.
const MAX_BATCH_BYTES: usize = MAX_FRAME / 4;
const POLL: Duration = Duration::from_millis(50);

/// To the session daemon that runs this shell, for a picker it runs itself:
/// see `nterm_session::shell::Program::pick`.
pub(crate) fn connect() -> Result<Connection, String> {
    let program = nterm_session::shell::Program::pick_from_environment()
        .ok_or("not running in an nterm pane whose shell a session daemon runs (NTERM_DAEMON is not set)")?;
    program.map(Connection).map_err(|error| format!("unable to reach the session daemon: {error}"))
}

/// The session daemon runs this shell and knows which pane shows it. It
/// has checked who is asking, so there is nothing to prove to the pane.
pub(crate) struct Connection(nterm_session::shell::Program);

impl Connection {
    fn send(&mut self, value: &Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_FRAME {
            return Err("request exceeds the 1 MiB message limit".into());
        }
        self.0.send(&bytes).map_err(|e| format!("connection lost: {e}"))
    }
    fn poll(&mut self) -> Result<Option<Value>, String> {
        use nterm_session::shell::Event;
        match self.0.receive(POLL) {
            None => Ok(None),
            Some(Event::Message(bytes)) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| format!("invalid message from the session daemon: {e}")),
            Some(Event::Refused(why)) => Err(why),
            // A pick connection is not closed for a pane, only lost.
            Some(Event::Closed | Event::Lost) => Err("the session daemon closed the connection".into()),
        }
    }
}

fn error_message(value: &Value) -> String {
    match (value["code"].as_str(), value["message"].as_str()) {
        (Some(code), Some(message)) => format!("{message} ({code})"),
        (_, Some(message)) => message.into(),
        _ => "the session daemon reported an error".into(),
    }
}

/// Bytes `value` takes as JSON, which is how the daemon measures it: a
/// string's quotes plus escapes, e.g. 2 bytes for `"` and 6 for a control
/// character.
fn encoded_len(value: &impl serde::Serialize) -> usize {
    struct Counter(usize);
    impl Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    serde_json::to_writer(&mut counter, value).expect("writing to a counter cannot fail");
    counter.0
}

/// Collect the next batch from `items`, waiting at most `POLL` for the first.
/// A row that would take the batch past one message waits in `held` for the
/// next. Returns `None` once the producer has finished and nothing is left.
fn next_batch(items: &Rows, held: &mut Option<Item>, next_id: &mut u64) -> Option<Vec<Value>> {
    let mut batch = Vec::new();
    let mut bytes = ENVELOPE;
    let first = match held.take() {
        Some(item) => item,
        None => match items.recv_timeout(POLL) {
            Ok(item) => item,
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => return Some(batch),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return None,
        },
    };
    let mut pending = Some(first);
    while let Some(item) = pending.take() {
        let row = json!({"id": next_id.to_string(), "text": item.text, "value": item.value});
        // And the comma before it.
        let size = encoded_len(&row) + 1;
        if ENVELOPE + size > MAX_FRAME {
            eprintln!("npick: skipping a row too large for one message of 1 MiB");
            *next_id += 1;
        } else if bytes + size > MAX_FRAME {
            *held = Some(item);
            break;
        } else {
            *next_id += 1;
            bytes += size;
            batch.push(row);
        }
        if batch.len() >= MAX_BATCH_ITEMS || bytes >= MAX_BATCH_BYTES {
            break;
        }
        pending = items.try_recv().ok();
    }
    Some(batch)
}

/// Open a picker with `opening`, the fields of an `open` message beside its
/// type and number (the daemon's `picker` and its `params`), and wait for
/// its result. Once the daemon says whether the picker takes rows, `rows`
/// is asked for them: it gives where they come from, or none, or says why
/// the picker should not go on. A picker that takes rows is always told
/// when there are no more, so one given none is empty, not loading.
pub(crate) fn run(
    mut connection: Connection,
    opening: Value,
    rows: impl FnOnce(bool) -> Result<Option<Rows>, String>,
) -> Result<Outcome, String> {
    let mut open = json!({"type":"open","request_id":REQUEST_ID});
    if let (Value::Object(open), Value::Object(opening)) = (&mut open, opening) {
        open.extend(opening);
    }
    connection.send(&open)?;
    let mut rows = Some(rows);
    let mut items = None;
    let mut held = None;
    let mut in_flight = false;
    // Until it is open, there is nothing to send.
    let mut ended = true;
    let mut sequence: u64 = 0;
    let mut next_id: u64 = 0;
    loop {
        // One batch in flight at a time; wait for its ack before the next.
        if !in_flight && !ended {
            let batch = match &items {
                Some(items) => next_batch(items, &mut held, &mut next_id),
                None => None,
            };
            match batch {
                Some(batch) if batch.is_empty() => {}
                Some(batch) => {
                    connection.send(&json!({"type":"items","request_id":REQUEST_ID,"sequence":sequence,"items":batch}))?;
                    sequence += 1;
                    in_flight = true;
                }
                None => {
                    let last = sequence.checked_sub(1);
                    connection.send(
                        &json!({"type":"end_items","request_id":REQUEST_ID,"last_sequence":last}),
                    )?;
                    ended = true;
                    in_flight = true;
                }
            }
        }
        let Some(message) = connection.poll()? else {
            continue;
        };
        match message["type"].as_str() {
            Some("opened") => {
                let takes = message["rows"].as_bool().ok_or("the session daemon did not say whether the picker takes rows")?;
                let asked = rows.take().ok_or("the session daemon said twice that the picker opened")?;
                match asked(takes) {
                    Ok(given) => {
                        items = given;
                        ended = !takes;
                    }
                    Err(why) => {
                        // The picker is over before it was used.
                        let _ = connection.send(&json!({"type":"cancel","request_id":REQUEST_ID}));
                        return Err(why);
                    }
                }
            }
            Some("ack" | "input_complete") => in_flight = false,
            Some("result") => {
                return match message["status"].as_str() {
                    Some("accepted") => {
                        Ok(Outcome::Accepted(message["selected"][0]["value"].clone()))
                    }
                    Some("cancelled") => Ok(Outcome::Cancelled),
                    _ => Err(error_message(&message)),
                };
            }
            _ => return Err("unexpected message from the session daemon".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_around_rows_fits_its_allowance() {
        let empty = json!({"type":"items","request_id":REQUEST_ID,"sequence":u64::MAX,"items":[]});
        assert_eq!(encoded_len(&empty), 80);
        assert!(encoded_len(&empty) <= ENVELOPE);
    }

    #[test]
    fn a_batch_is_one_message_and_only_a_row_larger_than_one_is_left_out() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let item = |text: String| Item { value: text.clone(), text };
        // As much as one message holds as JSON, though not as text: a
        // control character is 6 bytes escaped, text and value both hold
        // it, and the rest of the row and its comma are 32 bytes.
        let big = "\u{1}".repeat((MAX_FRAME - ENVELOPE - 32) / 12);
        tx.send(item("small".into())).unwrap();
        tx.send(item(big)).unwrap();
        tx.send(item("x".repeat(MAX_FRAME))).unwrap();
        tx.send(item("tail".into())).unwrap();
        drop(tx);
        let (mut held, mut next_id) = (None, 0);
        let mut sent = Vec::new();
        while let Some(batch) = next_batch(&rx, &mut held, &mut next_id) {
            let message = json!({"type":"items","request_id":REQUEST_ID,"sequence":u64::MAX,"items":batch});
            assert!(encoded_len(&message) <= MAX_FRAME);
            sent.push(batch.iter().map(|row| row["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>());
        }
        // The large row waits for a message of its own; the one too large
        // for any is left out, and its number is not given to another.
        assert_eq!(sent, [vec!["0"], vec!["1"], vec!["3"]]);
    }
}

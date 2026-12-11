//! In-process bus. Each subscriber has its own queue. A slow subscriber loses
//! the oldest frame.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, Weak};

use tokio::sync::Notify;

use crate::domain::events::envelope::{EventEnvelope, MESSAGE_DELTA, TOOL_OUTPUT};

/// Frames retained per subscriber before a delta, or else the oldest frame, is dropped.
pub const BUS_CAPACITY: usize = 1024;

/// Prefer dropping a streamed delta so a stored-message frame survives a burst.
/// A live preview the next frame or a refetch replaces: dropped first.
fn is_preview(event_type: &str) -> bool {
    event_type == MESSAGE_DELTA || event_type == TOOL_OUTPUT
}

/// The queued `tool_output` for the same call as `envelope`, which carries a
/// newer tail. Each snapshot holds the whole tail, so the older one has nothing
/// the newer lacks.
fn superseded<'a>(
    queue: &'a mut VecDeque<EventEnvelope>,
    envelope: &EventEnvelope,
) -> Option<&'a mut EventEnvelope> {
    if envelope.event_type != TOOL_OUTPUT {
        return None;
    }
    let call = envelope.data.get("tool_call_id")?;
    queue.iter_mut().find(|frame| {
        frame.event_type == TOOL_OUTPUT && frame.data.get("tool_call_id") == Some(call)
    })
}

fn make_room(queue: &mut VecDeque<EventEnvelope>) {
    if let Some(index) = queue.iter().position(|frame| is_preview(&frame.event_type)) {
        queue.remove(index);
    } else {
        queue.pop_front();
    }
}

struct Slot {
    queue: Mutex<VecDeque<EventEnvelope>>,
    notify: Notify,
    closed: Mutex<bool>,
}

/// Publishes envelopes to every current subscriber.
///
/// A publish with nobody listening is discarded. That is not an error: the
/// transcript is already written.
pub struct EventBus {
    capacity: usize,
    subscribers: Mutex<Vec<Weak<Slot>>>,
}

/// The read end of one subscription.
///
/// Dropping it unsubscribes. `recv` returns `None` when the bus is dropped.
pub struct EventSubscription {
    slot: Arc<Slot>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::with_capacity(BUS_CAPACITY)
    }

    fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            subscribers: Mutex::new(Vec::new()),
        }
    }

    /// Clone the envelope into every subscriber. A `tool_output` replaces one
    /// still queued for the same call. A full queue drops a `message_delta` or
    /// `tool_output` when one is queued, and otherwise drops the oldest.
    pub fn publish(&self, envelope: EventEnvelope) {
        let mut subscribers = self.subscribers.lock().expect("event bus subscribers");
        subscribers.retain(|weak| {
            let Some(slot) = weak.upgrade() else {
                return false;
            };
            if *slot.closed.lock().expect("event subscription") {
                return false;
            }
            let mut queue = slot.queue.lock().expect("event queue");
            if let Some(queued) = superseded(&mut queue, &envelope) {
                // A subscriber that has not read the last snapshot gets this one
                // in its place: one frame per running call, whatever the rate.
                *queued = envelope.clone();
                drop(queue);
                slot.notify.notify_one();
                return true;
            }
            if queue.len() >= self.capacity {
                make_room(&mut queue);
            }
            queue.push_back(envelope.clone());
            drop(queue);
            slot.notify.notify_one();
            true
        });
    }

    /// A bounded queue. Drop the subscription to unsubscribe.
    pub fn subscribe(&self) -> EventSubscription {
        let slot = Arc::new(Slot {
            queue: Mutex::new(VecDeque::new()),
            notify: Notify::new(),
            closed: Mutex::new(false),
        });
        self.subscribers
            .lock()
            .expect("event bus subscribers")
            .push(Arc::downgrade(&slot));
        EventSubscription { slot }
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for EventBus {
    fn drop(&mut self) {
        let subscribers = self.subscribers.lock().expect("event bus subscribers");
        for weak in subscribers.iter() {
            if let Some(slot) = weak.upgrade() {
                *slot.closed.lock().expect("event subscription") = true;
                slot.notify.notify_waiters();
            }
        }
    }
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        *self.slot.closed.lock().expect("event subscription") = true;
        self.slot.notify.notify_waiters();
    }
}

impl EventSubscription {
    pub async fn recv(&mut self) -> Option<EventEnvelope> {
        loop {
            if *self.slot.closed.lock().expect("event subscription") {
                return self.slot.queue.lock().expect("event queue").pop_front();
            }
            if let Some(envelope) = self.slot.queue.lock().expect("event queue").pop_front() {
                return Some(envelope);
            }
            self.slot.notify.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

    fn envelope(n: u64) -> EventEnvelope {
        typed(n, "robi.agent.v1.turn_started")
    }

    fn typed(n: u64, event_type: &str) -> EventEnvelope {
        EventEnvelope {
            specversion: "1.0".to_owned(),
            id: Uuid::from_u128(n as u128),
            source: "robi/agent".to_owned(),
            event_type: event_type.to_owned(),
            time: "2026-01-01T00:00:00.000Z".to_owned(),
            subject: "session".to_owned(),
            data: json!({ "n": n }),
        }
    }

    fn n_of(envelope: &EventEnvelope) -> u64 {
        envelope.data["n"].as_u64().expect("sequence")
    }

    #[tokio::test]
    async fn delivers_to_two_subscribers() {
        let bus = EventBus::new();
        let mut first = bus.subscribe();
        let mut second = bus.subscribe();

        bus.publish(envelope(1));

        assert_eq!(n_of(&first.recv().await.unwrap()), 1);
        assert_eq!(n_of(&second.recv().await.unwrap()), 1);
    }

    #[tokio::test]
    async fn publish_before_subscribe_is_discarded() {
        let bus = EventBus::new();
        bus.publish(envelope(1));
        let mut subscription = bus.subscribe();
        bus.publish(envelope(2));
        assert_eq!(n_of(&subscription.recv().await.unwrap()), 2);
    }

    #[tokio::test]
    async fn full_queue_drops_the_oldest_and_keeps_the_newest() {
        let bus = EventBus::with_capacity(2);
        let mut subscription = bus.subscribe();

        bus.publish(envelope(1));
        bus.publish(envelope(2));
        bus.publish(envelope(3));

        assert_eq!(n_of(&subscription.recv().await.unwrap()), 2);
        assert_eq!(n_of(&subscription.recv().await.unwrap()), 3);
    }

    #[tokio::test]
    async fn full_queue_drops_a_delta_before_a_stored_message_frame() {
        let bus = EventBus::with_capacity(2);
        let mut subscription = bus.subscribe();

        bus.publish(typed(1, "robi.agent.v1.message_added"));
        bus.publish(typed(2, MESSAGE_DELTA));
        bus.publish(typed(3, MESSAGE_DELTA));

        let first = subscription.recv().await.unwrap();
        let second = subscription.recv().await.unwrap();
        assert_eq!(first.event_type, "robi.agent.v1.message_added");
        assert_eq!(n_of(&first), 1);
        assert_eq!(second.event_type, MESSAGE_DELTA);
        assert_eq!(n_of(&second), 3);
    }

    #[tokio::test]
    async fn full_queue_drops_tool_output_before_a_stored_message_frame() {
        let bus = EventBus::with_capacity(2);
        let mut subscription = bus.subscribe();

        bus.publish(typed(1, TOOL_OUTPUT));
        bus.publish(typed(2, "robi.agent.v1.tool_call_updated"));
        bus.publish(typed(3, "robi.agent.v1.turn_finished"));

        let first = subscription.recv().await.unwrap();
        let second = subscription.recv().await.unwrap();
        assert_eq!(n_of(&first), 2);
        assert_eq!(n_of(&second), 3);
    }

    #[tokio::test]
    async fn a_tool_output_replaces_the_one_queued_for_the_same_call() {
        let bus = EventBus::new();
        let mut subscription = bus.subscribe();
        let snapshot = |n: u64, call: &str| {
            let mut envelope = typed(n, TOOL_OUTPUT);
            envelope.data["tool_call_id"] = serde_json::json!(call);
            envelope
        };

        bus.publish(snapshot(1, "a"));
        bus.publish(snapshot(2, "b"));
        bus.publish(typed(3, "robi.agent.v1.tool_call_updated"));
        bus.publish(snapshot(4, "a"));

        let frames: Vec<u64> = [
            subscription.recv().await.unwrap(),
            subscription.recv().await.unwrap(),
            subscription.recv().await.unwrap(),
        ]
        .iter()
        .map(n_of)
        .collect();
        assert_eq!(frames, vec![4, 2, 3]);
        assert!(bus.subscribers.lock().unwrap().iter().all(|weak| {
            weak.upgrade()
                .is_some_and(|slot| slot.queue.lock().unwrap().is_empty())
        }));
    }

    #[tokio::test]
    async fn unsubscribe_stops_delivery() {
        let bus = EventBus::new();
        let mut kept = bus.subscribe();
        let dropped = bus.subscribe();
        drop(dropped);

        bus.publish(envelope(7));

        assert_eq!(n_of(&kept.recv().await.unwrap()), 7);
        assert!(bus.subscribers.lock().unwrap().iter().all(|weak| {
            weak.upgrade()
                .is_some_and(|slot| !*slot.closed.lock().unwrap())
        }));
        assert_eq!(
            bus.subscribers
                .lock()
                .unwrap()
                .iter()
                .filter(|weak| weak.strong_count() > 0)
                .count(),
            1
        );
    }
}

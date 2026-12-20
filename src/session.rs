use crate::synthesis::Clip;
use parking_lot::Mutex;
use songbird::{tracks::TrackHandle, CoreEvent, Event, EventContext, EventHandler};
use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
    time::Instant,
};
use tokio::sync::{watch, Mutex as AsyncMutex, Notify};

pub enum Content {
    Text(String),
    Entrance(Clip),
}
pub struct Job {
    pub content: Content,
    pub generation: u64,
    pub accepted: Instant,
    pub id: u64,
}

pub struct State {
    pub queue: VecDeque<Job>,
    pub generation: u64,
    pub connected: bool,
    pub reserved: bool,
    pub connection_epoch: u64,
    pub manual: bool,
    pub failures: u32,
    pub last_attempt: Option<Instant>,
    pub track: Option<TrackHandle>,
}

pub struct Session {
    pub state: Mutex<State>,
    pub control: AsyncMutex<()>,
    pub wake: Notify,
    pub change: watch::Sender<u64>,
    pub worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl Session {
    pub fn new() -> Arc<Self> {
        let (change, _) = watch::channel(0);
        Arc::new(Self {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                generation: 0,
                connected: false,
                reserved: false,
                connection_epoch: 0,
                manual: false,
                failures: 0,
                last_attempt: None,
                track: None,
            }),
            control: AsyncMutex::new(()),
            wake: Notify::new(),
            change,
            worker: Mutex::new(None),
        })
    }

    pub fn stop(&self) {
        let mut state = self.state.lock();
        state.generation = state.generation.wrapping_add(1);
        state.queue.clear();
        if let Some(track) = state.track.take() {
            let _ = track.stop();
        }
        self.change.send_replace(state.generation);
    }

    pub fn install_events(self: &Arc<Self>, call: &mut songbird::Call) {
        let epoch = {
            let mut state = self.state.lock();
            state.connection_epoch = state.connection_epoch.wrapping_add(1);
            state.connection_epoch
        };
        call.remove_all_global_events();
        for event in [
            CoreEvent::DriverConnect,
            CoreEvent::DriverReconnect,
            CoreEvent::DriverDisconnect,
        ] {
            call.add_global_event(
                Event::Core(event),
                ConnectionEvent {
                    session: Arc::downgrade(self),
                    epoch,
                },
            );
        }
    }

    pub fn connection_update(&self, epoch: u64, connected: bool) {
        let mut state = self.state.lock();
        // 破棄したドライバーから遅れて届くDisconnectで新しい接続を落とさない。
        if state.connection_epoch != epoch {
            return;
        }
        state.connected = connected && !state.manual;
        if !connected {
            if let Some(track) = state.track.take() {
                let _ = track.stop();
            }
        }
        drop(state);
        self.wake.notify_one();
    }
}

struct ConnectionEvent {
    session: Weak<Session>,
    epoch: u64,
}
#[async_trait::async_trait]
impl EventHandler for ConnectionEvent {
    async fn act(&self, context: &EventContext<'_>) -> Option<Event> {
        if let Some(session) = self.session.upgrade() {
            let connected = !matches!(context, EventContext::DriverDisconnect(_));
            session.connection_update(self.epoch, connected);
        }
        None
    }
}

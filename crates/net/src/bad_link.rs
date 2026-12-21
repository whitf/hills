//! A deliberately bad network link, for tests and for trying the game
//! under poor conditions on one machine.
//!
//! [`BadLink`] is a UDP relay: clients connect to it instead of the server,
//! and it forwards packets both ways late, unevenly late, or not at all.
//! It sees only datagrams, so the whole real stack runs through it.

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How bad the link is. Applied to each direction separately, so a round
/// trip takes twice `delay`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LinkParams {
    /// Added to every packet.
    pub delay: Duration,
    /// Each packet gets up to this much more or less delay, uniformly, so
    /// packets can arrive out of order.
    pub jitter: Duration,
    /// Fraction of packets dropped, `0..=1`.
    pub loss: f32,
}

/// A running relay. Dropping it stops the relay.
pub struct BadLink {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// A packet waiting out its delay.
struct Queued {
    due: Instant,
    data: Vec<u8>,
    /// `Some(client)`: to that client. `None`: to the server, through the
    /// socket of the client at this index.
    to_client: Option<SocketAddr>,
    upstream: usize,
}

impl BadLink {
    /// Starts a relay on a free local port that forwards to `server`.
    /// `seed` fixes which packets are dropped and how late each one is.
    pub fn spawn(server: SocketAddr, params: LinkParams, seed: u64) -> io::Result<Self> {
        let listen = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        listen.set_nonblocking(true)?;
        let addr = listen.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("bad-link".into())
            .spawn(move || relay(&listen, server, params, seed, &stopped))?;
        Ok(Self {
            addr,
            stop,
            thread: Some(thread),
        })
    }

    /// The address clients connect to in place of the server's.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

impl Drop for BadLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// xorshift64*: small, seeded, and good enough to pick packets to drop.
struct Rng(u64);

impl Rng {
    /// Uniform in `0..1`.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn relay(listen: &UdpSocket, server: SocketAddr, params: LinkParams, seed: u64, stop: &AtomicBool) {
    let mut rng = Rng(seed | 1);
    // One socket toward the server per client, so the server sees each
    // client at its own address.
    let mut upstreams: Vec<(SocketAddr, UdpSocket)> = Vec::new();
    let mut index_of: HashMap<SocketAddr, usize> = HashMap::new();
    let mut queue: Vec<Queued> = Vec::new();
    let mut buf = [0u8; 2048];

    // `None`: the packet is lost.
    let due = |rng: &mut Rng| {
        if rng.next() < f64::from(params.loss) {
            return None;
        }
        let jitter = params.jitter.as_secs_f64() * (2.0 * rng.next() - 1.0);
        let delay = (params.delay.as_secs_f64() + jitter).max(0.0);
        Some(Instant::now() + Duration::from_secs_f64(delay))
    };

    while !stop.load(Ordering::Relaxed) {
        // Client → server.
        while let Ok((len, from)) = listen.recv_from(&mut buf) {
            let upstream = match index_of.get(&from) {
                Some(&i) => i,
                None => {
                    let Ok(socket) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) else {
                        continue;
                    };
                    if socket.set_nonblocking(true).is_err() || socket.connect(server).is_err() {
                        continue;
                    }
                    upstreams.push((from, socket));
                    index_of.insert(from, upstreams.len() - 1);
                    upstreams.len() - 1
                }
            };
            if let Some(due) = due(&mut rng) {
                queue.push(Queued {
                    due,
                    data: buf[..len].to_vec(),
                    to_client: None,
                    upstream,
                });
            }
        }
        // Server → client.
        for (i, (client, socket)) in upstreams.iter().enumerate() {
            while let Ok(len) = socket.recv(&mut buf) {
                if let Some(due) = due(&mut rng) {
                    queue.push(Queued {
                        due,
                        data: buf[..len].to_vec(),
                        to_client: Some(*client),
                        upstream: i,
                    });
                }
            }
        }
        // Deliver what is due. A failed send is one more lost packet.
        let now = Instant::now();
        queue.retain(|p| {
            if p.due > now {
                return true;
            }
            let _ = match p.to_client {
                Some(client) => listen.send_to(&p.data, client),
                None => upstreams[p.upstream].1.send(&p.data),
            };
            false
        });
        std::thread::sleep(Duration::from_millis(1));
    }
}

//! Lists a map's features: `cargo run -p hills-sim --example map_info -- <seed>`.
//! Handy for pointing `hills --screenshot --camera x,z,dist` at something.

use hills_sim::{Map, Shape, SimConfig};

fn main() {
    let seed = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let config = SimConfig::default();
    let map = Map::generate(seed, &config.terrain, &config.map);
    println!("seed {seed}: {} features", map.features().len());
    for z in config.map.ford_zs(map.terrain().extent()) {
        println!("ford at x {:.0}, z {z:.0}", config.map.river_x(z));
    }
    for f in map.features() {
        let c = f.shape.center();
        let size = match f.shape {
            Shape::Circle { radius, .. } => format!("radius {radius:.1}"),
            Shape::Box { half, angle, .. } => {
                format!(
                    "{:.1} x {:.1}, angle {angle:.2}",
                    half.x * 2.0,
                    half.y * 2.0
                )
            }
        };
        println!("{:?} at {:.0},{:.0} ({size})", f.kind, c.x, c.y);
    }
}

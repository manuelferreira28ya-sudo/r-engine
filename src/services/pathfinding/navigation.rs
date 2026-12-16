//! A bounded walk on one horizontal layer with small curbs and seams. Use the Workspace's collision
//! index at the call. Check clearance along every segment, including between waypoints. Unsupported
//! queries return None (the caller reports missing).

use glam::{Vec2, Vec3, Vec3Swizzles};
use rustc_hash::FxHashSet;

use crate::{
    Engine, InstanceId, reflection::EnumItemId, value::Value,
    world::{broadphase, grid, query::{self, Shape}},
};

// Local limits, independent of Studio's 3,000 stud request limit. Bound the world walk, visibility graph,
// its collision tests and the result separately. A tiny spacing must not allocate an unbounded point list.
const DETOUR: f32 = 128.0;
const MAX_PARTS: usize = 512;
const MAX_BARRIERS: usize = 512;
const MAX_NODES: usize = 512;
const MAX_TESTS: usize = 2_000_000;
const MAX_POINTS: usize = 4096;
const EPS: f32 = 0.001;
// Studio 0.750.0.7502041 server: crossing 80 x 30 strips, a seam 1.99 studs wide passed, 2 did
// not. A 6-stud strip raised 1 stud passed, 1.01 did not. These are bounds for this approximation.
const SEAM: f32 = 2.0;
const CURB: f32 = 1.0;

#[derive(Clone, Copy)]
pub(super) struct Agent {
    pub radius: f32,
    pub height: f32,
    pub spacing: f32,
    pub jump: bool,
    pub unsupported: bool,
}

impl Default for Agent {
    // https://create.roblox.com/docs/characters/pathfinding#path-creation
    fn default() -> Self {
        Self { radius: 2.0, height: 5.0, spacing: 4.0, jump: true, unsupported: false }
    }
}

pub(super) struct Waypoint {
    pub position: Vec3,
    pub material: EnumItemId,
}

#[derive(Default)]
pub(super) struct Route {
    pub points: Vec<Waypoint>,
    /// Keep the support level for occlusion, even when the first waypoint is on a curb.
    level: f32,
}

#[derive(Clone, Copy)]
struct Rect {
    lo: Vec2,
    hi: Vec2,
}

impl Rect {
    fn contains(self, point: Vec2) -> bool {
        self.lo.cmple(point).all() && self.hi.cmpge(point).all()
    }

    fn barrier(self, radius: f32) -> Barrier {
        Barrier { centre: (self.lo + self.hi) * 0.5, x: Vec2::X, half: (self.hi - self.lo) * 0.5 + radius }
    }

    /// Only the part of a curb under a low ceiling loses headroom. Computing this intersection
    /// also keeps the same clearance when either a floor or a ceiling spans several panels.
    fn low_ceiling(self, bottom: f32, agent: Agent, curbs: &[Floor], blocked: &mut Vec<Barrier>) -> Option<()> {
        for curb in curbs {
            if bottom >= curb.y + agent.height { continue; }
            let lo = curb.bounds.lo.max(self.lo - agent.radius);
            let hi = curb.bounds.hi.min(self.hi + agent.radius);
            if hi.cmpgt(lo).all() {
                if blocked.len() >= MAX_BARRIERS { return None; }
                blocked.push(Rect { lo, hi }.barrier(0.0));
            }
        }
        Some(())
    }

    /// The narrow gap between two opposing edges, only where they actually overlap. Neither a
    /// corner contact nor two undersized stepping stones can supply an agent-wide approach.
    fn seam(self, other: Self, diameter: f32) -> Option<Self> {
        let mut lo = self.lo.max(other.lo);
        let mut hi = self.hi.min(other.hi);
        for axis in 0..2 {
            let gap = lo[axis] - hi[axis];
            let across = 1 - axis;
            if gap > 0.0 && gap < SEAM && hi[across] - lo[across] >= diameter
                && (self.hi - self.lo)[axis].min((other.hi - other.lo)[axis]) >= diameter
            {
                std::mem::swap(&mut lo[axis], &mut hi[axis]);
                return Some(Self { lo, hi });
            }
        }
        None
    }
}

/// A rectangle in the floor plane, already expanded by the agent's radius. The corners use square
/// clearance (conservative for a round agent). An upright wall can have any yaw.
#[derive(Clone, Copy)]
struct Barrier {
    centre: Vec2,
    x: Vec2,
    half: Vec2,
}

impl Barrier {
    fn local(self, point: Vec2) -> Vec2 {
        let d = point - self.centre;
        Vec2::new(self.x.dot(d), self.x.perp_dot(d))
    }

    fn corners(self) -> [Vec2; 4] {
        // Just outside the faces, so a rounded float on the connecting segment stays clear too.
        let x = self.x * (self.half.x + 0.02);
        let z = self.x.perp() * (self.half.y + 0.02);
        [self.centre - x - z, self.centre - x + z, self.centre + x - z, self.centre + x + z]
    }

    /// Does any of the segment, including its endpoints, enter the open rectangle? A segment running
    /// exactly alongside a face has sufficient clearance. This also handles a zero-length segment.
    fn crosses(self, from: Vec2, to: Vec2) -> bool {
        let a = self.local(from);
        let b = self.local(to);
        let (mut enter, mut exit) = (0.0f32, 1.0f32);
        for axis in 0..2 {
            let h = self.half[axis];
            if a[axis].min(b[axis]) >= h || a[axis].max(b[axis]) <= -h {
                return false;
            }
            let d = b[axis] - a[axis];
            if d != 0.0 {
                let t = (-h - a[axis]) / d;
                let u = (h - a[axis]) / d;
                enter = enter.max(t.min(u));
                exit = exit.min(t.max(u));
            }
        }
        enter < exit
    }
}

#[derive(Clone, Copy)]
struct Floor {
    part: InstanceId,
    bounds: Rect,
    bottom: f32,
    y: f32,
    material: EnumItemId,
}

struct Layer {
    bounds: Rect,
    y: f32,
    floors: Vec<Floor>,
    curbs: Vec<Floor>,
    barriers: Vec<Barrier>,
    /// Bounds of unsupported geometry. It only matters if the walk would touch it.
    unknown: Vec<Barrier>,
}

impl Layer {
    /// Read collidable Workspace parts only. A WorldModel keeps its own index. Never promote a mesh's
    /// bounding box, a tilted part or a moving platform into ground.
    fn read(engine: &Engine, agent: Agent, from: Vec3, to: Vec3, level: Option<f32>) -> Option<Self> {
        if agent.unsupported || !from.is_finite() || !to.is_finite() || from.abs().max(to.abs()).max_element() > 32768.0
            || !(EPS..=64.0).contains(&agent.radius) || !(EPS..=64.0).contains(&agent.height) || agent.spacing.is_nan() || agent.spacing <= 0.0
        {
            return None;
        }
        let margin = DETOUR + agent.radius;
        let depth = agent.height.max(5.0);
        if (from.y - to.y).abs() > depth {
            return None;
        }
        let lo = from.min(to) - Vec3::new(margin, depth + EPS, margin);
        let hi = from.max(to) + Vec3::new(margin, agent.height + CURB, margin);
        let bounds = Rect { lo: lo.xz(), hi: hi.xz() };
        let world = broadphase::take_in(engine, engine.world().workspace).0?;
        let mut state = engine.state.borrow_mut();
        let r = &engine.reflection;
        let anchored = r.name_id("Anchored")?;
        let material = r.name_id("Material")?;
        let part = r.class_id("Part")?;
        let modifier = r.class_id("PathfindingModifier")?;
        let link = r.class_id("PathfindingLink")?;
        let model = r.class_id("Model")?;
        let humanoid = r.class_id("Humanoid")?;
        let links = state.dom.count_of_class(link);
        if links > MAX_PARTS || (links != 0 && state.dom.instances_of_class(link).iter().any(|&id| state.dom.is_descendant_of(id, engine.world().workspace))) {
            return None;
        }
        let mut nearby = Vec::new();
        let mut visited = 0;
        broadphase::visit_box(&mut state, world, lo, hi, grid::ANCHORED, |id, entry| {
            visited += 1;
            let (centre, reach) = query::world_reach(&entry.solid);
            if (centre - reach).cmple(hi).all() && (centre + reach).cmpge(lo).all() {
                nearby.push((id, *entry, centre, reach));
            }
            visited <= 8192
        });
        if visited > 8192 {
            return None;
        }
        // A 0.750 server walked straight from, to and through an R6 rig. Even a single anchored
        // block named "Wall" in a Model with a Humanoid was ignored. Do not ignore a wall merely
        // because of its name, or a Workspace's other parts because it holds a Humanoid.
        if state.dom.count_of_class(humanoid) != 0 {
            let mut rigs = FxHashSet::default();
            let mut others = FxHashSet::default();
            nearby.retain(|(id, ..)| {
                let mut parent = state.dom.parent_of(*id);
                while let Some(node) = parent {
                    if node == engine.world().workspace {
                        break;
                    }
                    if !others.contains(&node) {
                        if rigs.contains(&node) || (r.class(state.dom.class_of(node)).is_a(model) && state.dom.find_child_of_class(node, humanoid).is_some()) {
                            rigs.insert(node);
                            return false;
                        }
                        others.insert(node);
                    }
                    parent = state.dom.parent_of(node);
                }
                true
            });
        }
        if nearby.len() > MAX_PARTS {
            return None;
        }
        nearby.sort_unstable_by_key(|(id, ..)| *id);
        let mut floors = Vec::new();
        for &(id, entry, centre, reach) in &nearby {
            if state.dom.find_child_of_class(id, modifier).is_some() {
                return None;
            }
            if !entry.can_collide || !r.class(state.dom.at(id).class).is_a(part) || !matches!(entry.solid.shape, Shape::Box(_))
                || !state.dom.boolean(id, anchored).unwrap_or(false)
            {
                continue;
            }
            let m = entry.solid.frame.matrix3;
            if m.y_axis.x.abs().max(m.y_axis.z.abs()) > 1e-6 || m.x_axis.x.abs().min(m.x_axis.z.abs()) > 1e-6 {
                continue;
            }
            floors.push(Floor {
                part: id,
                bounds: Rect { lo: (centre - reach).xz(), hi: (centre + reach).xz() },
                bottom: centre.y - reach.y,
                y: centre.y + reach.y,
                material: state.dom.raw_get(id, material).and_then(Value::as_enum)?,
            });
        }
        // Project only flat published ground. Keep tilted faces, the sides of walls and
        // overhangs as conservative bounds. A distant voxel need not disable an indoor path.
        let mut panels = Vec::new();
        let collidable = r.name_id("CanCollide")?;
        let terrain = state.terrain_surface.part_in(&state, engine.world().workspace)
            .filter(|&id| state.dom.boolean(id, collidable) != Some(false));
        if state.terrain.edits_near(lo, hi) { return None; }
        if let Some(id) = terrain {
            for panel in state.terrain_surface.walk_panels(lo, hi)? {
                if panels.len() == 8192 { return None; }
                if let Some(name) = panel.floor {
                    if floors.len() >= MAX_PARTS { return None; }
                    floors.push(Floor { part: id, bounds: Rect { lo: panel.lo.xz(), hi: panel.hi.xz() },
                        bottom: panel.lo.y, y: panel.hi.y, material: r.enum_item("Material", name)? });
                }
                panels.push(panel);
            }
        }
        let ground = |point: Vec3| floors.iter()
            .filter(|floor| floor.bounds.contains(point.xz()) && floor.y <= point.y + EPS && floor.y >= point.y - depth)
            .map(|floor| floor.y).max_by(f32::total_cmp);
        let y = if let Some(level) = level {
            level // Rechecking a saved route: removing the floor blocks it, even when there is a lower one.
        } else {
            let (a, b) = (ground(from), ground(to));
            let y = a.or(b)?.min(b.or(a)?);
            if a.zip(b).is_some_and(|(a, b)| (a - b).abs() > CURB) || from.y.min(to.y) + EPS < y || from.y.max(to.y) > y + depth + CURB {
                return None;
            }
            y
        };
        // A curb raises an already walkable surface. It cannot extend the footprint of a floor
        // across a hole. Suspended and unanchored blocks are still obstacles.
        let curbs: Vec<_> = floors.iter().copied().filter(|f| f.bottom <= y + EPS && f.y > y + EPS && f.y <= y + CURB).collect();
        floors.retain(|floor| (floor.y - y).abs() <= EPS);
        let mut barriers = Vec::new();
        let mut unknown = Vec::new();
        for panel in panels {
            if panel.hi.y <= y + EPS || panel.lo.y >= y + agent.height + CURB { continue; }
            let bounds = Rect { lo: panel.lo.xz(), hi: panel.hi.xz() };
            let set = if panel.water { &mut unknown } else { &mut barriers };
            if panel.lo.y < y + agent.height {
                if set.len() >= MAX_BARRIERS { return None; }
                set.push(bounds.barrier(agent.radius));
            } else {
                bounds.low_ceiling(panel.lo.y, agent, &curbs, set)?;
            }
        }
        // A start or finish buried inside a thick wall can lie behind every exposed face.
        // Test the core of each endpoint too. Swimming needs a different planner.
        if terrain.is_some() {
            for p in [from, to] {
                let centre = Vec3::new(p.x, y + agent.height * 0.5, p.z);
                let at = (centre / 4.0).floor().as_ivec3();
                let cell = state.terrain.get(at);
                if cell.is_water() { return None; }
                if cell.read() == 1.0 || state.terrain.enclosed_solid(at) {
                    barriers.push(Rect { lo: p.xz(), hi: p.xz() }.barrier(agent.radius));
                }
            }
        }
        for (id, entry, centre, reach) in nearby {
            let bottom = centre.y - reach.y;
            if !entry.can_collide || centre.y + reach.y <= y + EPS || bottom >= y + agent.height + CURB || curbs.iter().any(|f| f.part == id) {
                continue;
            }
            if bottom >= y + agent.height {
                // A low ceiling can clear the base and still hit the head above a curb. Only
                // exclude the overlap, using a conservative world box for a turned ceiling.
                let ceiling = Rect { lo: (centre - reach).xz(), hi: (centre + reach).xz() };
                ceiling.low_ceiling(bottom, agent, &curbs, &mut barriers)?;
                continue;
            }
            let m = entry.solid.frame.matrix3;
            if let Shape::Box(half) = entry.solid.shape
                && r.class(state.dom.at(id).class).is_a(part) && m.y_axis.x.abs().max(m.y_axis.z.abs()) <= 1e-6
            {
                barriers.push(Barrier { centre: centre.xz(), x: Vec2::new(m.x_axis.x, m.x_axis.z), half: half.xz() + agent.radius });
            } else {
                unknown.push(Barrier { centre: centre.xz(), x: Vec2::X, half: reach.xz() + agent.radius });
            }
        }
        drop(state);
        if barriers.len() > MAX_BARRIERS {
            return None;
        }
        let mut layer = Self { bounds, y, floors, curbs, barriers, unknown };
        layer.close_gaps(agent.radius)?;
        Some(layer)
    }

    /// Only actual coplanar faces can span a seam. A seam cannot itself span another. Then in
    /// each X strip the floor union is a list of Z intervals. Make every remaining uncovered
    /// interval an obstacle before expanding by the radius.
    fn close_gaps(&mut self, radius: f32) -> Option<()> {
        let count = self.floors.len();
        for i in 0..count {
            let floor = self.floors[i];
            for j in 0..i {
                if let Some(bounds) = floor.bounds.seam(self.floors[j].bounds, radius * 2.0) {
                    if self.floors.len() >= MAX_PARTS {
                        return None;
                    }
                    self.floors.push(Floor { bounds, ..floor });
                }
            }
        }
        let Rect { lo, hi } = self.bounds;
        let mut cuts = vec![lo.x, hi.x];
        for floor in &self.floors {
            cuts.extend([floor.bounds.lo.x.max(lo.x), floor.bounds.hi.x.min(hi.x)]);
        }
        cuts.sort_unstable_by(f32::total_cmp);
        cuts.dedup();
        let mut spans = Vec::new();
        for xs in cuts.windows(2) {
            spans.clear();
            for floor in &self.floors {
                let b = floor.bounds;
                if b.lo.x < xs[1] && b.hi.x > xs[0] {
                    spans.push((b.lo.y.max(lo.y), b.hi.y.min(hi.y)));
                }
            }
            spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let mut end = lo.y;
            for &(z, next) in spans.iter().chain([&(hi.y, hi.y)]) {
                if z > end {
                    let a = Vec2::new(xs[0], end);
                    let b = Vec2::new(xs[1], z);
                    self.barriers.push(Rect { lo: a, hi: b }.barrier(radius));
                    if self.barriers.len() > MAX_BARRIERS {
                        return None;
                    }
                }
                end = end.max(next);
            }
        }
        self.bounds = Rect { lo: lo + radius, hi: hi - radius };
        Some(())
    }

    fn clear(&self, a: Vec2, b: Vec2) -> bool {
        !self.barriers.iter().any(|barrier| barrier.crosses(a, b))
    }

    fn waypoint(&self, p: Vec2) -> Option<Waypoint> {
        let floor = self.floors.iter().find(|f| f.bounds.contains(p))?;
        let top = self.curbs.iter().filter(|f| f.bounds.contains(p)).max_by(|a, b| a.y.total_cmp(&b.y)).unwrap_or(floor);
        Some(Waypoint { position: Vec3::new(p.x, top.y, p.y), material: top.material })
    }

    /// Keep all turning points. Sample the floor along each leg, then space the walk over that
    /// height profile. This is a local approximation, not Studio's smoothed navigation surface.
    fn sample(&self, route: &[Vec2], spacing: f32) -> Option<Vec<Waypoint>> {
        let mut points = vec![self.waypoint(route[0])?];
        for pair in route.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if self.unknown.iter().any(|barrier| barrier.crosses(a, b)) {
                return None;
            }
            let length = a.distance(b);
            if length == 0.0 {
                continue;
            }
            let count = ((length / spacing).ceil() as usize).max(1);
            if count > MAX_POINTS - points.len() {
                return None;
            }
            let mut previous = points.last()?.position;
            let (mut walked, mut next) = (0.0, spacing);
            for i in 1..=count {
                let at = if i == count { b } else { a.lerp(b, (i as f32 * spacing) / length) };
                let point = self.waypoint(at)?;
                let span = previous.distance(point.position);
                while next < walked + span - EPS {
                    if points.len() >= MAX_POINTS - 1 {
                        return None;
                    }
                    let p = previous.lerp(point.position, ((next - walked) / span).clamp(0.0, 1.0));
                    let mut sample = self.waypoint(p.xz())?;
                    sample.position.y = sample.position.y.max(p.y);
                    points.push(sample);
                    next += spacing;
                }
                previous = point.position;
                walked += span;
                if i == count {
                    points.push(point);
                }
            }
        }
        Some(points)
    }

    /// A* over visible corners. A node's position in this list breaks ties, independent of hash or
    /// collision index iteration order. Only the current node's edges are tested, no quadratic storage.
    fn route(&self, from: Vec2, to: Vec2) -> Option<Vec<Vec2>> {
        if !self.clear(from, from) || !self.clear(to, to) {
            return Some(Vec::new());
        }
        if self.clear(from, to) {
            return Some(vec![from, to]);
        }
        let mut nodes = vec![from, to];
        for barrier in &self.barriers {
            for p in barrier.corners() {
                if self.bounds.contains(p) && self.clear(p, p) && !nodes.contains(&p) {
                    nodes.push(p);
                    if nodes.len() > MAX_NODES {
                        return None;
                    }
                }
            }
        }
        let mut cost = vec![f32::INFINITY; nodes.len()];
        let mut parent = vec![0; nodes.len()];
        let mut closed = vec![false; nodes.len()];
        let mut budget = MAX_TESTS;
        cost[0] = 0.0;
        loop {
            let estimate = |i: usize| cost[i] + nodes[i].distance(to);
            let Some(i) = (0..nodes.len()).filter(|&i| !closed[i] && cost[i].is_finite())
                .min_by(|&a, &b| estimate(a).total_cmp(&estimate(b))) else {
                return Some(Vec::new());
            };
            if i == 1 {
                let mut path = vec![to];
                let mut p = i;
                while p != 0 {
                    p = parent[p];
                    path.push(nodes[p]);
                }
                path.reverse();
                return Some(path);
            }
            closed[i] = true;
            for j in 1..nodes.len() {
                if closed[j] {
                    continue;
                }
                let next = cost[i] + nodes[i].distance(nodes[j]);
                if next < cost[j] {
                    budget = budget.checked_sub(self.barriers.len())?;
                    if self.clear(nodes[i], nodes[j]) {
                        cost[j] = next;
                        parent[j] = i;
                    }
                }
            }
        }
    }
}

pub(super) fn compute(engine: &Engine, agent: Agent, from: Vec3, to: Vec3) -> Option<Route> {
    let layer = Layer::read(engine, agent, from, to, None)?;
    if from.xz() == to.xz() {
        return Some(Route::default());
    }
    let route = layer.route(from.xz(), to.xz())?;
    if route.is_empty() {
        // A failed walk cannot rule out a jump or a detour beyond the clipped search region.
        let clipped = layer.floors.iter().any(|f| !layer.bounds.contains(f.bounds.lo) || !layer.bounds.contains(f.bounds.hi));
        return (!agent.jump && !clipped).then(Route::default);
    }
    Some(Route { points: layer.sample(&route, agent.spacing)?, level: layer.y })
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Obstruction {
    pub first: usize,
    pub last: usize,
}

/// The first newly obstructed stretch ahead, as one-based waypoint indices. In the 0.750 Studio
/// scene, a wall spanning x=8.5..11.5 on a path 0,4,...,20 gives 3 from 1 or 2, -1 from 3 on.
/// Don't count the obstruction the starting point is already in a second time.
/// The outer None means unsupported, Some(None) means clear.
pub(super) fn occlusion(engine: &Engine, agent: Agent, route: &Route, start: usize) -> Option<Option<Obstruction>> {
    let points = &route.points;
    let from = points.first()?.position;
    let to = points.last()?.position;
    let layer = Layer::read(engine, agent, from, to, Some(route.level))?;
    let mut clear = start == 1 || layer.clear(points[start - 1].position.xz(), points[start - 1].position.xz());
    for (i, pair) in points.windows(2).enumerate().skip(start - 1) {
        let (a, b) = (pair[0].position.xz(), pair[1].position.xz());
        if layer.unknown.iter().any(|barrier| barrier.crosses(a, b)) {
            return None;
        }
        if clear && !layer.clear(a, b) {
            let first = i + 2;
            let mut last = first;
            for point in &points[first..] {
                let p = point.position.xz();
                if layer.clear(p, p) {
                    break;
                }
                last += 1;
            }
            return Some(Some(Obstruction { first, last }));
        }
        clear = clear || layer.clear(b, b);
    }
    Some(None)
}

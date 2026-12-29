struct Frame {
    clip: mat4x4<f32>,
    eye: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    // Width, height, pixels per point, 1 to draw the edges of the triangles.
    view: vec4<f32>,
    // Cross section: what lies beyond this plane is hidden. Normal and distance.
    cut: vec4<f32>,
    // Middle and half size of the scene, to know how large to draw the cut plane.
    mid: vec4<f32>,
    // Color of what is pointed at, and 1 while erasing.
    aim: vec4<f32>,
    // Color of what would be erased, and how many corners the frame being drawn has.
    warn: vec4<f32>,
    // Its corners in pixels, two to an entry.
    lasso: array<vec4<f32>, 64>,
}
struct Item {
    move_by: vec4<f32>,
    color: vec4<f32>,
    paint: vec4<f32>,
    // Emphasis, step toward the eye, hatched when cut, darkness behind.
    look: vec4<f32>,
    // Triangles a part is cut at are colored only beyond this plane. No plane but 1 at the end:
    // paint isn't shown.
    until: vec4<f32>,
    // 1 where the frame being drawn picks, 1 to show nothing but painted triangles, 1 to show
    // nothing from behind, and how strongly the model's own colors show.
    act: vec4<f32>,
}
@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> item: Item;

struct MeshOut {
    @builtin(position) @invariant clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) paint: f32,
    // Which corner of its triangle: how far from the side across from each.
    @location(3) corner: vec3<f32>,
    // The model's own color, clear where it has none.
    @location(4) tint: vec4<f32>,
}

@vertex
fn mesh_vs(@builtin(vertex_index) i: u32, @location(0) p: vec3<f32>, @location(1) n: vec3<f32>, @location(2) paint: f32, @location(4) tint: vec4<f32>) -> MeshOut {
    var o: MeshOut;
    let k = i % 3u;
    o.corner = vec3(f32(k == 0u), f32(k == 1u), f32(k == 2u));
    o.world = p + item.move_by.xyz;
    o.clip = frame.clip * vec4(o.world, 1.0);
    o.clip.z -= item.look.y * o.clip.w;
    o.normal = n;
    o.paint = paint;
    o.tint = tint;
    return o;
}

// How much of a pixel the edges of its triangle cover. Where triangles get as small as the lines
// they fade to a light tone, so a dense sculpt stays readable.
fn wire(i: MeshOut) -> f32 {
    if (frame.view.w < 0.5) { return 0.0; }
    let step = fwidth(i.corner);
    let near = min(min(i.corner.x / step.x, i.corner.y / step.y), i.corner.z / step.z);
    let small = max(max(step.x, step.y), step.z) * frame.view.z;
    let line = 1.0 - smoothstep(0.35 * frame.view.z, 0.35 * frame.view.z + 1.0, near);
    return line * mix(0.85, 0.12, smoothstep(0.08, 0.35, small));
}

fn hidden(p: vec3<f32>) -> bool { return dot(p, frame.cut.xyz) > frame.cut.w; }

fn corner(k: i32) -> vec2<f32> {
    let two = frame.lasso[k / 2];
    return select(two.xy, two.zw, k % 2 == 1);
}

// Whether a pixel lies in the frame being drawn.
fn framed(p: vec2<f32>) -> bool {
    let n = i32(frame.warn.w);
    var in = false;
    var b = corner(max(n - 1, 0));
    for (var k = 0; k < n; k++) {
        let a = corner(k);
        if ((a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x) { in = !in; }
        b = a;
    }
    return in;
}

// Whether paint shows here, as far as the plane a part is cut at goes.
fn reached(i: MeshOut) -> bool {
    let none = dot(item.until.xyz, item.until.xyz) < 0.5;
    if (none || i.paint < 4.5 || i.paint > 5.5) { return !(none && item.until.w > 0.0); }
    return dot(i.world, item.until.xyz) >= item.until.w;
}

fn shade(i: MeshOut, front: bool) -> vec3<f32> {
    let v = normalize(frame.eye.xyz - i.world);
    var n = normalize(i.normal);
    if (dot(n, v) < 0.0) { n = -n; }
    let back = normalize(cross(frame.right.xyz, frame.up.xyz));
    let key = normalize(frame.right.xyz * -0.45 + frame.up.xyz * 0.65 + back * 0.75);
    let fill = normalize(frame.right.xyz * 0.8 + frame.up.xyz * -0.1 + back * 0.5);
    // 1 is painted, 2 a missed spot, 3 what a click would paint, 4 what it would erase, 5 painted
    // up to the cut. From 6 to 8 the cut runs across the triangle, where it is 7.
    let on = (i.paint > 0.5 && i.paint < 1.5) || (i.paint > 3.5 && i.paint < 5.5) || i.paint > 7.0;
    // Missed spots stand out from the paint round them.
    let missed = i.paint > 1.5 && i.paint < 2.5;
    let tint = select(item.paint.rgb, vec3(0.90, 0.10, 0.12), missed);
    let own = mix(item.color.rgb, i.tint.rgb, i.tint.a * item.act.w);
    var c = mix(own, tint, select(0.0, item.paint.a, (on || missed) && reached(i)));
    let erase = frame.aim.w > 0.5;
    if (on == erase && ((i.paint > 2.5 && i.paint < 4.5) || (item.act.x > 0.5 && front && framed(i.clip.xy)))) {
        // Stripes tell what is only pointed at from what is painted already.
        let across = abs(fract((i.clip.x + i.clip.y) / (12.0 * frame.view.z)) - 0.5) * 2.0;
        let stripe = smoothstep(0.42, 0.58, across);
        c = mix(c, select(frame.aim.rgb, frame.warn.rgb, erase), 0.55 + 0.4 * stripe);
    }
    if (!front) { c = mix(c, vec3(0.55, 0.16, 0.12), 0.6); }
    let sky = 0.5 + 0.5 * n.z;
    let wrap = max(dot(n, key) * 0.8 + 0.2, 0.0);
    let light = 0.20 + 0.16 * sky + 0.78 * wrap * wrap + 0.16 * max(dot(n, fill), 0.0);
    // Colors of the model's own are lit more evenly, so they look like the ones in the panel.
    var lit = c * mix(light, 0.35 + 0.70 * light, i.tint.a * item.act.w);
    let h = normalize(key + v);
    lit += vec3(0.10) * pow(max(dot(n, h), 0.0), 28.0);
    // A soft darkening toward the silhouette makes folds readable.
    let rim = 1.0 - max(dot(n, v), 0.0);
    lit *= 1.0 - 0.28 * rim * rim * rim;
    // Below zero it shows its own color instead, however little light it gets.
    lit = mix(lit, select(frame.aim.rgb, c, item.look.x < 0.0), abs(item.look.x));
    return mix(lit, lit * 0.12, wire(i));
}

@fragment
fn mesh_fs(i: MeshOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if (hidden(i.world) || (item.act.y > 0.5 && !reached(i)) || (item.act.z > 0.5 && !front)) { discard; }
    return vec4(shade(i, front), 1.0);
}

// Like tinted glass: clear where it faces you, denser toward the edges.
@fragment
fn glass_fs(i: MeshOut) -> @location(0) vec4<f32> {
    if (hidden(i.world)) { discard; }
    let facing = abs(dot(normalize(i.normal), normalize(frame.eye.xyz - i.world)));
    let a = max(mix(0.80, 0.34, smoothstep(0.0, 0.8, facing)), wire(i) * 0.7);
    return vec4(shade(i, true) * a * (1.15 + 0.65 * item.look.w), a);
}

// Keys behind the glass, lit up again so they stand out.
@fragment
fn lamp_fs(i: MeshOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    if (hidden(i.world) || !front) { discard; }
    return vec4(shade(i, true) * 0.7, 0.7);
}

// Only depth or the stencil is written.
@fragment
fn mark_fs(i: MeshOut) -> @location(0) vec4<f32> {
    if (hidden(i.world)) { discard; }
    return vec4(0.0);
}

// The cut plane, drawn only where the stencil says it is inside something.
struct CapOut { @builtin(position) clip: vec4<f32>, @location(0) world: vec3<f32> }
@vertex
fn cap_vs(@builtin(vertex_index) i: u32) -> CapOut {
    let n = frame.cut.xyz;
    let c = frame.mid.xyz - n * (dot(frame.mid.xyz, n) - frame.cut.w);
    let u = abs(n.yzx) * (f32(i & 1u) * 2.0 - 1.0);
    let v = abs(n.zxy) * (f32(i >> 1u) * 2.0 - 1.0);
    var o: CapOut;
    o.world = c + (u + v) * frame.mid.w;
    o.clip = frame.clip * vec4(o.world, 1.0);
    return o;
}
@fragment
fn cap_fs(i: CapOut) -> @location(0) vec4<f32> {
    let across = abs(fract((i.clip.x + i.clip.y) / (9.0 * frame.view.z)) - 0.5) * 9.0;
    let hatch = (1.0 - smoothstep(0.35, 1.1, across)) * item.look.z;
    return vec4(item.color.rgb * mix(0.94, 0.62, hatch), 1.0);
}

struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn line_vs(
    @builtin(vertex_index) i: u32,
    @location(0) a: vec3<f32>, @location(1) b: vec3<f32>,
    @location(2) color: vec4<f32>, @location(3) width: f32,
) -> LineOut {
    var pa = frame.clip * vec4(a, 1.0);
    var pb = frame.clip * vec4(b, 1.0);
    // Keep both ends in front of the eye.
    let near = 0.01;
    if (pa.w < near && pb.w > near) { pa = mix(pb, pa, (pb.w - near) / (pb.w - pa.w)); }
    if (pb.w < near && pa.w > near) { pb = mix(pa, pb, (pa.w - near) / (pa.w - pb.w)); }
    let half = frame.view.xy * 0.5;
    let sa = pa.xy / pa.w * half;
    let sb = pb.xy / pb.w * half;
    var d = sb - sa;
    if (length(d) < 1e-4) { d = vec2(1.0, 0.0); }
    d = normalize(d);
    let side = vec2(-d.y, d.x) * select(-1.0, 1.0, (i & 1u) == 1u);
    let end = select(-1.0, 1.0, (i & 2u) == 2u);
    var p = select(pa, pb, (i & 2u) == 2u);
    let off = (side + d * end * 0.5) * width * 0.5 * frame.view.z;
    p = vec4(p.xy + off / half * p.w, p.z - 0.00035 * p.w, p.w);
    var o: LineOut;
    o.clip = p;
    o.color = vec4(color.rgb * color.a, color.a);
    return o;
}

@fragment
fn line_fs(i: LineOut) -> @location(0) vec4<f32> { return i.color; }

// Behind something: pale dashes, so it never reads as the line in front.
@fragment
fn ghost_fs(i: LineOut) -> @location(0) vec4<f32> {
    let at = floor(i.clip.xy / (4.5 * frame.view.z));
    if ((i32(at.x) + i32(at.y)) % 2 != 0) { discard; }
    return i.color * 0.45;
}

// Behind everything: a quiet vertical gradient. Item colors are top and bottom.
struct SkyOut { @builtin(position) clip: vec4<f32>, @location(0) t: f32 }
@vertex
fn sky_vs(@builtin(vertex_index) i: u32) -> SkyOut {
    let p = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    var o: SkyOut;
    o.clip = vec4(p * 2.0 - 1.0, 1.0, 1.0);
    o.t = 1.0 - p.y;
    return o;
}
@fragment
fn sky_fs(i: SkyOut) -> @location(0) vec4<f32> {
    let noise = fract(sin(dot(i.clip.xy, vec2(12.9898, 78.233))) * 43758.547) / 255.0;
    return vec4(mix(item.color.rgb, item.paint.rgb, i.t) + noise, 1.0);
}

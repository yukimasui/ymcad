// 図面の線を、`egui` が描くのと同じ見た目で描く（ADR-0092）。
//
// インスタンス 1 つが、線分か、つながった線の弦 1 本。点を 1 列に並べ、同じ列を 1 つずつずらして 4 回渡すので、
// 弦の前後の点も読める。`STOP` などの印は `gpu.rs` が前に足す。
//
// 縁・真ん中・縁の 3 本の帯に広げる（`egui` と同じ割り方。1 本にすると、とても小さい円で、折り重なった所が
// 濃くなる）。縁のぼかしは、線の真ん中からの距離で画素ごとに決める。`egui` は三角形の頂点の色でぼかすが、
// どちらも真ん中からの距離に比例するので、同じ濃さになる。

struct View {
    // egui の点で数えた画面の大きさ。
    screen_size: vec2f,
    // 画面の座標 = at + (点 - pivot) * scale（`viewport.rs` の `Placed`）。
    pivot: vec2f,
    at: vec2f,
    scale: f32,
    // 1 画素の幅。
    pixel: f32,
    // 見えている範囲の左上と右下。
    seen: vec4f,
    // 線の幅 3 通り。
    widths: vec3f,
    // 縁のぼかしの幅。
    feather: f32,
    // 線種ごとの、線・隙間・線・隙間の長さ。実線は全部 0。
    patterns: array<vec4f, 4>,
    // 線種ごとの、破線の長さの目盛り 1 つが模様の何周期か（`gpu.rs` の `turns`）。
    turns: array<vec4u, 4>,
}
@group(0) @binding(0) var<uniform> view: View;

struct Points {
    @location(0) before: vec2f,
    @location(1) from_: vec2f,
    @location(2) color: vec4f,
    @location(3) style: u32,
    // `LIMITS` で比べる大きさか、黒丸の半径（図面の長さ）。破線なら使わない。
    @location(4) value: f32,
    @location(5) to: vec2f,
    @location(6) to_style: u32,
    @location(7) after: vec2f,
    // `value` と同じ 4 バイト。破線なら、曲線の始点から `from_` までの長さの、下の 32 桁。
    @location(8) travelled: u32,
}

struct Shaded {
    @invariant @builtin(position) position: vec4f,
    // 線の真ん中からの距離。
    @location(0) across: f32,
    // `from_` からの、線に沿った長さ。
    @location(1) along: f32,
    @location(2) @interpolate(flat) color: vec4f,
    // 消える所までの幅、線の長さ、手前と先の端が線の端か（1 か 0）。
    @location(3) @interpolate(flat) line: vec4f,
    // `along` が 0 の所の、模様の始まりからの長さ（1 周期より短い）、画面の座標、進む向き（画素に寄せないなら 0）。
    @location(4) @interpolate(flat) dash: vec3f,
    // 線・隙間・線・隙間の長さ。
    @location(5) @interpolate(flat) pattern: vec4f,
    // 縁が消えていく幅。
    @location(6) @interpolate(flat) soft: f32,
    // 線なら 0、ほかは形（`SHAPE_SHIFT` の値）。
    @location(7) @interpolate(flat) shape: u32,
    // 矢印の 3 つの辺から外側への距離。黒丸は、真ん中からの差（x と y）。
    @location(8) edges: vec3f,
}

// 小さい字の、前後の線の帯を切り離す角（`text.rs` の `SHARP_TURN`）。
const SHARP_TURN = -0.2;
// 小さい字をこれより薄くする高さ（`text.rs` の `FADED_PX`）。
const FADED_PX = 8.0;
// 読めない字の代わりの線の濃さ（`text.rs` の `LINE_INSTEAD_OPACITY`）。
const LINE_INSTEAD_OPACITY = 0.5;
// 模様の点の半径（`hatch.rs` の `DOT_RADIUS_PX`）。
const DOT_RADIUS_PX = 1.0;

// これより差が小さければ、ちょうど縦か横の線とみなす [点]。`f32` の丸めで分かれないように。
const UPRIGHT = 1.0 / 2048.0;

// 境い目ちょうどのはずの値が、`f32` の計算でわずかに下がっていても切り上げる。1.25 倍の画面の破線は、
// 端が次々と境い目に乗るので、これが無いと線の端が 1 画素ずれる。幅は、4K の画面の端での `f32` の 1 目盛り。
const NEARLY_HALF = 0.5 + 1.0 / 4096.0;

fn round_half_up(v: f32) -> f32 {
    return floor(v + NEARLY_HALF);
}

fn to_pixel_center(v: f32) -> f32 {
    return (round_half_up(v / view.pixel - 0.5) + 0.5) * view.pixel;
}

// 幅 `width` の線の真ん中を、画素に合わせる（epaint の `Stroke::round_center_to_pixel`）。
fn to_crisp_center(v: f32, width: f32) -> f32 {
    let is_odd = fract(width / view.pixel * 0.5 + 0.25) > 0.5;
    if width <= view.pixel || is_odd {
        return to_pixel_center(v);
    }
    return round_half_up(v / view.pixel) * view.pixel;
}

// 線の手前と先の端を、画素に合わせる。`way` は進む向き。
fn to_crisp_ends(ends: vec2f, way: f32) -> vec2f {
    let inward = 0.25 * view.feather * way;
    return vec2f(to_pixel_center(ends.x + inward), to_pixel_center(ends.y - inward));
}

fn turned(v: vec2f) -> vec2f {
    return vec2f(v.y, -v.x);
}

// `p` から `p + d` までの、`lo`〜`hi` に入っている所の割合。入っていなければ x > y。
fn part_inside(p: vec2f, d: vec2f, lo: vec2f, hi: vec2f) -> vec2f {
    var part = vec2f(0.0, 1.0);
    for (var i = 0; i < 2; i++) {
        if d[i] == 0.0 {
            if p[i] < lo[i] || p[i] > hi[i] {
                return vec2f(1.0, 0.0);
            }
            continue;
        }
        let one = (lo[i] - p[i]) / d[i];
        let other = (hi[i] - p[i]) / d[i];
        part = vec2f(max(part.x, min(one, other)), min(part.y, max(one, other)));
    }
    return part;
}

// 向き `own` の弦と、隣の弦（向き `next`）のつなぎ目の、線の端への向き。
fn joint(own: vec2f, next: vec2f, style: u32) -> vec2f {
    let middle = (turned(own) + turned(next)) * 0.5;
    let squared = dot(middle, middle);
    if ((style >> WHEN_SHIFT) & 7u) == SMALL {
        // 尖った角は、つながずに切り離す。
        return select(middle / squared, turned(own), dot(own, next) <= SHARP_TURN);
    }
    if squared < 0.5 && (style & LOOP) == 0u {
        // 直角より鋭い角は、切り落とす。
        let cut = (turned(own) + normalize(middle)) * 0.5;
        return cut / dot(cut, cut);
    }
    return middle / squared;
}

fn on_screen(p: vec2f) -> vec4f {
    let share = p / view.screen_size;
    return vec4f(2.0 * share.x - 1.0, 1.0 - 2.0 * share.y, 0.0, 1.0);
}

fn placed(p: vec2f) -> vec2f {
    return view.at + (p - view.pivot) * view.scale;
}

// 台形の濃さ（`Shade`）。
fn shade_of(style: u32, value: f32) -> f32 {
    let percent = f32((style >> SHADE_SHIFT) & 127u);
    let power = f32((style >> SHADE_POWER_SHIFT) & 127u) / SHADE_POWER_STEPS;
    if power == 0.0 {
        return percent / 100.0;
    }
    let grown = percent * pow(MIN_PATTERN_PX / (value * view.scale), power);
    return clamp(floor(grown), 25.0, 50.0) / 100.0;
}

// 掛けた答えの、上の 32 桁。
fn high_half(a: u32, b: u32) -> u32 {
    let low = (a & 0xffffu) * (b & 0xffffu);
    let one = (a >> 16u) * (b & 0xffffu) + (low >> 16u);
    let other = (a & 0xffffu) * (b >> 16u) + (one & 0xffffu);
    return (a >> 16u) * (b >> 16u) + (one >> 16u) + (other >> 16u);
}

// 破線の `from_` が、模様の始まりからどれだけ進んだ所か。1 周期より短い。
//
// 始点からの長さは何億画素にもなり、`f32` で掛けると、模様より細かい桁が残らない。整数で掛けて、何周目かの桁は
// あふれさせて捨てる。
fn dash_start(points: Points) -> f32 {
    let linetype = (points.style >> LINETYPE_SHIFT) & 3u;
    let turn = view.turns[linetype];
    let part = points.travelled * turn.x + high_half(points.travelled, turn.y)
        + (points.style >> DASH_SHIFT) * turn.y;
    return f32(part) / 4294967296.0 * dot(view.patterns[linetype], vec4f(1.0));
}

// 線のほかの形。
fn filled(corner: u32, points: Points) -> Shaded {
    var out: Shaded;
    out.position = vec4f(0.0, 0.0, 0.0, 1.0);
    out.shape = (points.style >> SHAPE_SHIFT) & 7u;
    out.soft = view.feather;
    out.color = points.color;
    if out.shape == QUAD {
        // 帯の順。`before`・`from_`・`to`・`after` の順に並んだ角。
        var corners = array<vec2f, 4>(points.before, points.from_, points.after, points.to);
        out.position = on_screen(placed(corners[min(corner, 3u)]));
        out.color *= shade_of(points.style, points.value);
        return out;
    }
    if out.shape == TRIANGLE {
        var corners = array<vec2f, 3>(placed(points.before), placed(points.from_), placed(points.to));
        let turn = (corners[1] - corners[0]).x * (corners[2] - corners[0]).y
            - (corners[1] - corners[0]).y * (corners[2] - corners[0]).x;
        let outward = select(-1.0, 1.0, turn > 0.0);
        let at = min(corner, 2u);
        let before = corners[(at + 2u) % 3u];
        let here = corners[at];
        let after = corners[(at + 1u) % 3u];
        // 縁のぼかしの分だけ、辺を外へ動かす。角は、動かした辺の交わる所。
        let sides = turned(normalize(here - before)) + turned(normalize(after - here));
        let p = here + sides * outward * view.feather / dot(sides, sides);
        out.position = on_screen(p);
        for (var i = 0u; i < 3u; i++) {
            let side = turned(normalize(corners[(i + 1u) % 3u] - corners[i])) * outward;
            out.edges[i] = dot(p - corners[i], side);
        }
        return out;
    }
    var radius = DOT_RADIUS_PX;
    if out.shape == DISC {
        radius = points.value * view.scale;
        // 囲む四角の対角線の長さで比べる。
        if radius * 2.0 * sqrt(2.0) < MIN_FILL_PX {
            return out;
        }
    }
    // 残りの角は、最後の角に重ねる。
    let last = min(corner, 3u);
    let toward = vec2f(select(-1.0, 1.0, (last & 1u) != 0u), select(-1.0, 1.0, last > 1u));
    let away = toward * (radius + view.feather);
    out.position = on_screen(placed(points.from_) + away);
    out.edges = vec3f(away, 0.0);
    out.line.x = radius;
    return out;
}

@vertex
fn vs_main(@builtin(vertex_index) corner: u32, points: Points) -> Shaded {
    // どの角も同じ点なら、何も描かれない。
    var out: Shaded;
    out.position = vec4f(0.0, 0.0, 0.0, 1.0);
    if (points.style & STOP) != 0u {
        return out;
    }
    let when = (points.style >> WHEN_SHIFT) & 7u;
    if when != 0u {
        var limits = LIMITS;
        let size = points.value * view.scale;
        if size < limits[when].x || size >= limits[when].y {
            return out;
        }
    }
    if ((points.style >> SHAPE_SHIFT) & 7u) != 0u {
        return filled(corner, points);
    }
    let is_far = (corner & 1u) != 0u;
    let band = corner >> 1u;
    let width = view.widths[(points.style >> WIDTH_SHIFT) & 3u];
    // 小さい字は、真ん中が濃く、外へ消えていく帯で描く（`text.rs` の `SmallLines`）。
    let is_small = when == SMALL;
    if is_small && (points.style & WEDGE) != 0u {
        return out;
    }
    // 細い線は、幅を保って薄くする。端のぼかしも付かない。
    let is_thin = is_small || width <= 0.9 * view.feather;
    let outer = select(
        select(0.5 * (width + view.feather), view.feather, is_thin),
        0.5 * (width + view.pixel),
        is_small,
    );
    out.soft = select(view.feather, outer, is_small);
    let inner = select(0.5 * (width - view.feather), 0.0, is_thin);
    let across = vec4f(outer, inner, -inner, -outer)[band];
    let cap = select(view.feather, 0.0, is_thin);
    out.color = points.color * select(1.0, width / view.feather, is_thin && !is_small);
    if is_small {
        out.color *= min(points.value * view.scale / FADED_PX, 1.0);
    } else if when == UNREADABLE {
        out.color *= LINE_INSTEAD_OPACITY;
    }

    // `at` からの差で計算する。
    let start = (points.from_ - view.pivot) * view.scale;
    let step = (points.to - points.from_) * view.scale;
    let lo = view.seen.xy - view.at - width;
    let hi = view.seen.zw - view.at + width;
    let part = part_inside(start, step, lo, hi);
    if part.x > part.y {
        return out;
    }
    if (points.style & WEDGE) != 0u {
        // 切り落とした角の、2 本の弦の間。
        let own = normalize(points.from_ - points.before);
        let next = normalize(points.after - points.to);
        let outside = select(-1.0, 1.0, dot(turned(own), next) < 0.0);
        let tip = select(joint(own, next, 0u), joint(next, own, 0u), is_far);
        out.across = max(across, 0.0);
        out.position = on_screen(view.at + start + tip * outside * out.across);
        out.line = vec4f(outer, 0.0, 0.0, 0.0);
        out.pattern = view.patterns[(points.style >> LINETYPE_SHIFT) & 3u];
        out.dash.x = dash_start(points);
        return out;
    }
    let a = start + step * part.x;
    var b = start + step * part.y;
    if part.y == 1.0 {
        // 次の弦の始点と同じ計算をする。丸めが違うと、つなぎ目に穴が開くか、2 度塗りになる。
        b = (points.to - view.pivot) * view.scale;
    }
    out.pattern = view.patterns[(points.style >> LINETYPE_SHIFT) & 3u];

    if (points.style & SEGMENT) != 0u {
        var from_ = view.at + a;
        var to = view.at + b;
        // 縮小して点になった線には、模様が無い。
        if all(abs(to - from_) < vec2f(UPRIGHT)) {
            out.pattern = vec4f(0.0);
        }
        let is_dashed = out.pattern.x > 0.0;
        let is_vertical = abs(to.x - from_.x) < UPRIGHT;
        // 縮小すると端の差は消えるので、向きは図面の長さで決める。
        var way = vec2f(1.0, 0.0);
        if any(points.to != points.from_) {
            way = normalize(points.to - points.from_);
        }
        var is_snapped = false;
        for (var i = 0; i < 2; i++) {
            // `i` が 0 なら縦の線、1 なら横の線。
            if abs(to[i] - from_[i]) >= UPRIGHT {
                continue;
            }
            let other = 1 - i;
            is_snapped = true;
            from_[i] = to_crisp_center(from_[i], width);
            to[i] = from_[i];
            let sign = select(-1.0, 1.0, from_[other] < to[other]);
            way = vec2f(0.0);
            way[other] = sign;
            if is_dashed {
                // 端は、模様の線 1 本ずつを画素に合わせる（`dashes`）。
                out.dash = vec3f(0.0, from_[other], sign);
            } else {
                let ends = to_crisp_ends(vec2f(from_[other], to[other]), sign);
                from_[other] = ends.x;
                to[other] = ends.y;
            }
        }
        if is_snapped && !is_dashed && all(abs(to - from_) < vec2f(0.5 * view.pixel)) {
            // 点になった線は、1 画素の四角を塗る（`ink.rs` の `speck`）。
            let thick = max(width, view.pixel);
            let size = select(vec2f(view.pixel, thick), vec2f(thick, view.pixel), is_vertical);
            let toward = vec2f(select(-0.5, 0.5, is_far), select(-0.5, 0.5, band < 2u));
            out.position = on_screen(from_ + toward * size);
            out.color = points.color * min(width / view.pixel, 1.0);
            out.line = vec4f(outer, 0.0, 0.0, 0.0);
            return out;
        }
        // とても短い線は、画素に寄せると前後が入れ替わる。
        if dot(to - from_, way) < 0.0 {
            way = -way;
        }
        let long = dot(to - from_, way);
        // 画素に寄せた模様の線は、もとの端より少し外へ出ることがある。
        let beyond = select(cap, cap + view.pixel, is_snapped && is_dashed);
        let end = select(from_ - way * beyond, to + way * beyond, is_far);
        out.position = on_screen(end + turned(way) * across);
        out.across = across;
        out.along = select(-beyond, long + beyond, is_far);
        let has_caps = select(1.0, 0.0, is_thin || (is_snapped && is_dashed));
        out.line = vec4f(outer, long, has_caps, has_caps);
        return out;
    }

    let own = normalize(points.to - points.from_);
    let starts_here = (points.style & CAP) != 0u;
    let ends_here = (points.to_style & CAP) != 0u;
    var p = view.at;
    if is_far {
        var edge = turned(own);
        if !ends_here && part.y == 1.0 {
            edge = joint(own, normalize(points.after - points.to), points.style);
        }
        p += b + edge * across;
        if ends_here {
            p += own * cap;
        }
    } else {
        var edge = turned(own);
        if !starts_here && part.x == 0.0 {
            edge = joint(own, normalize(points.from_ - points.before), points.style);
        }
        p += a + edge * across;
        if starts_here {
            p -= own * cap;
        }
    }
    out.position = on_screen(p);
    out.across = across;
    out.along = dot(p - view.at - a, own);
    let caps = vec2f(f32(starts_here && !is_thin), f32(ends_here && !is_thin));
    out.line = vec4f(outer, distance(a, b), caps);
    out.dash.x = dash_start(points) + part.x * length(step);
    return out;
}

// 線の `lo` から `hi` までの、`along` での濃さ。
fn cover(along: f32, lo: f32, hi: f32) -> f32 {
    return clamp(1.0 - max(lo - along, along - hi) / view.feather, 0.0, 1.0);
}

// 模様の線 1 本（`along` で数えた `lo` から `hi`）の濃さ。
fn dash(in: Shaded, lo: f32, hi: f32) -> f32 {
    let way = in.dash.z;
    if way == 0.0 {
        // 線の端より先から始まるものは、縁のぼかしも出さない。
        return select(cover(in.along, lo, hi), 0.0, in.line.w > 0.0 && lo >= in.line.y);
    }
    let from_ = max(lo, 0.0);
    let to = min(hi, in.line.y);
    if from_ >= to {
        return 0.0;
    }
    let ends = to_crisp_ends(in.dash.y + way * vec2f(from_, to), way);
    if abs(ends.x - ends.y) < 0.5 * view.pixel {
        let away = abs(in.along - (ends.x - in.dash.y) * way);
        return select(0.0, 1.0, away < 0.5 * view.pixel);
    }
    // とても短いものは、画素に寄せると前後が入れ替わる。
    let on_line = (ends - in.dash.y) * way;
    return cover(in.along, min(on_line.x, on_line.y), max(on_line.x, on_line.y));
}

fn dashes(in: Shaded) -> f32 {
    let p = in.pattern;
    let period = p.x + p.y + p.z + p.w;
    // いまいる 1 周期の始まり。前と次の周期の、いちばん近い線まで見る。
    let start = floor((in.dash.x + in.along) / period) * period - in.dash.x;
    let second = p.x + p.y;
    var alpha = dash(in, start, start + p.x);
    alpha = max(alpha, dash(in, start + second, start + second + p.z));
    alpha = max(alpha, dash(in, start - p.w - p.z, start - p.w));
    return max(alpha, dash(in, start + period, start + period + p.x));
}

fn shade(in: Shaded) -> vec4f {
    if in.shape == QUAD {
        return in.color;
    }
    if in.shape == TRIANGLE {
        let beyond = max(in.edges.x, max(in.edges.y, in.edges.z));
        return in.color * clamp(0.5 - beyond / view.feather, 0.0, 1.0);
    }
    if in.shape != 0u {
        return in.color * clamp(0.5 + (in.line.x - length(in.edges.xy)) / view.feather, 0.0, 1.0);
    }
    var alpha = clamp((in.line.x - abs(in.across)) / in.soft, 0.0, 1.0);
    if in.line.z > 0.0 {
        alpha = min(alpha, 1.0 + in.along / view.feather);
    }
    if in.line.w > 0.0 {
        alpha = min(alpha, 1.0 - (in.along - in.line.y) / view.feather);
    }
    if in.pattern.x > 0.0 {
        alpha = min(alpha, dashes(in));
    }
    return in.color * max(alpha, 0.0);
}

@fragment
fn fs_gamma(in: Shaded) -> @location(0) vec4f {
    return shade(in);
}

// 画面の側が sRGB へ直すとき（egui の `fs_main_linear_framebuffer` と同じ）。
@fragment
fn fs_linear(in: Shaded) -> @location(0) vec4f {
    let color = shade(in);
    let lower = color.rgb / 12.92;
    let higher = pow((color.rgb + 0.055) / 1.055, vec3f(2.4));
    return vec4f(select(higher, lower, color.rgb < vec3f(0.04045)), color.a);
}

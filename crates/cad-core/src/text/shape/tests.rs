use super::*;
use crate::geom::tolerance::eq_len;
use crate::geom::Line;
use std::f64::consts::{FRAC_PI_4, TAU};

/// JIS X 0208 の全部の文字（1 行が 1 区）。
const JIS: &str = include_str!("../../../assets/strokefont/jisx0208.txt");

const H_ALIGNS: [HAlign; 3] = [HAlign::Left, HAlign::Center, HAlign::Right];
const V_ALIGNS: [VAlign; 3] = [VAlign::Top, VAlign::Middle, VAlign::Baseline];

fn text(content: &str) -> Text {
    Text::new(Point2::ORIGIN, 1.0, content)
}

/// 揃え・向き・行の数・折り返しの組み合わせ。
fn variety() -> Vec<Text> {
    let mut out = Vec::new();
    for content in ["Ab漢", "1 行目\n二行目は長い\ng"] {
        for h in H_ALIGNS {
            for v in V_ALIGNS {
                for degrees in [0.0_f64, 30.0, 90.0, 135.0, 180.0, -90.0, -100.0] {
                    out.push(Text {
                        position: Point2::new(30.0, -7.0),
                        height: 2.5,
                        rotation: degrees.to_radians(),
                        align: TextAlign::new(h, v),
                        width_factor: 0.8,
                        line_spacing: 1.2,
                        wrap_width: Some(9.0),
                        content: content.to_owned(),
                    });
                }
            }
        }
    }
    out
}

/// `t` の行の中身。
fn lines(t: &Text) -> Vec<&str> {
    t.layout().lines.iter().map(|l| l.text).collect()
}

/// 幅 `width`（大文字の高さが 1）で折り返した行。
fn wrapped(content: &str, width: f64) -> Vec<String> {
    let t = Text {
        wrap_width: Some(width),
        ..text(content)
    };
    lines(&t).into_iter().map(str::to_owned).collect()
}

/// 角の並び順を気にせず、2 つの枠が同じ場所か。
fn same_place(a: [Point2; 4], b: [Point2; 4]) -> bool {
    a.iter().all(|p| {
        b.iter()
            .any(|q| p.dist(*q) < 1000.0 * crate::geom::tolerance::EPS_LEN)
    })
}

/// `a` を `f` で写した線が `b` と重なるか。
fn same_strokes(a: &Text, b: &Text, f: impl Fn(Point2) -> Point2) -> bool {
    let (a, b) = (a.strokes(), b.strokes());
    a.len() == b.len()
        && a.iter().zip(&b).all(|(a, b)| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| f(*a).dist(*b) < 0.000_001)
        })
}

#[test]
fn bbox_holds_every_stroke_of_every_character_and_little_else() {
    let extra = "ÅÄÖåäöøß°±⌀Ωμ|jgpqy〪〫\u{AC00}";
    for c in JIS.chars().chain(extra.chars()) {
        let t = text(&c.to_string());
        if t.validate().is_err() {
            assert!(
                c.is_whitespace() || c.is_control(),
                "{c:?} が図形にならない"
            );
            continue;
        }
        // 字送りの幅と大文字の高さの四角から 2 割と、字の線。ここから出てはいけない。
        let mut allowed =
            Aabb::from_points([Point2::new(0.0, -0.2), Point2::new(t.layout().width(), 1.2)]);
        let b = t.bbox();
        for p in t.strokes().into_iter().flatten() {
            assert!(b.expanded(EPS).contains(p), "{c} の線が範囲を出る");
            allowed = allowed.union_point(p);
        }
        assert!(
            allowed.expanded(EPS).contains_aabb(&b),
            "{c} の範囲が広すぎる"
        );
    }
}

/// 浮動小数点の丸めの余裕。
const EPS: f64 = crate::geom::tolerance::EPS_LEN;

#[test]
fn bbox_holds_the_strokes_and_the_frame_of_every_placement() {
    for t in variety() {
        let b = t.bbox().expanded(EPS);
        assert!(t.strokes().into_iter().flatten().all(|p| b.contains(p)));
        assert!(t.frame().into_iter().all(|p| b.contains(p)));
    }
}

#[test]
fn the_anchor_is_where_the_alignment_says() {
    let mut t = text("AB\nABCD");
    let widths: Vec<f64> = t.layout().lines.iter().map(|l| l.width).collect();
    let origins = |t: &Text| -> Vec<Point2> { t.layout().lines.iter().map(|l| l.origin).collect() };
    // 左揃え・最後の行のベースライン。
    assert!(origins(&t)[0].eq_tol(Point2::new(0.0, Text::LINE_PITCH)));
    assert!(origins(&t)[1].eq_tol(Point2::ORIGIN));

    t.align = TextAlign::new(HAlign::Right, VAlign::Top);
    assert!(origins(&t)[0].eq_tol(Point2::new(-widths[0], -1.0)));
    assert!(origins(&t)[1].eq_tol(Point2::new(-widths[1], -1.0 - Text::LINE_PITCH)));

    t.align = TextAlign::new(HAlign::Center, VAlign::Middle);
    let half = 0.5 * (1.0 + Text::LINE_PITCH);
    assert!(origins(&t)[1].eq_tol(Point2::new(-0.5 * widths[1], -half)));

    // 行送りの倍率は間隔だけ、幅の倍率は横だけに効く。
    t.line_spacing = 2.0;
    t.width_factor = 0.5;
    let o = origins(&t);
    assert!(eq_len(o[0].y - o[1].y, 2.0 * Text::LINE_PITCH));
    assert!(eq_len(t.layout().width(), 0.5 * widths[1]));
}

#[test]
fn an_unrotated_capital_stands_on_the_baseline() {
    let b = Aabb::from_points(text("H").strokes().into_iter().flatten());
    assert!(eq_len(b.min.y, 0.0) && eq_len(b.max.y, 1.0));
    // 90 度回すと、上が左を向く。
    let up = Text {
        rotation: FRAC_PI_2,
        ..text("H")
    };
    let b = Aabb::from_points(up.strokes().into_iter().flatten());
    assert!(eq_len(b.min.x, -1.0) && eq_len(b.max.x, 0.0) && b.min.y > 0.0);
}

#[test]
fn long_lines_break_between_words_and_between_japanese_characters() {
    // 語の途中では切らず、折り返した所の空白は消える。
    assert_eq!(wrapped("one two three", 6.0), ["one two", "three"]);
    // 漢字とかなは 1 文字ごと（全角は 115/84 ≒ 1.37）。
    assert_eq!(
        wrapped("図面の文字を折る", 4.2),
        ["図面の", "文字を", "折る"]
    );
    // 和文と欧文の境目でも切れる。
    assert_eq!(wrapped("部品ABC", 3.0), ["部品", "ABC"]);
    // 自分で入れた改行は残り、空の行もそのまま。
    assert_eq!(wrapped("a\n\nb", 100.0), ["a", "", "b"]);
    // 折り返さなければ、空白も含めてそのまま。
    assert_eq!(lines(&text(" a  b ")), [" a  b "]);
}

#[test]
fn punctuation_stays_with_its_neighbour() {
    // 「。」だけが次の行へ落ちない。前の字と一緒に送る。
    assert_eq!(wrapped("図面だ。次", 4.2), ["図面", "だ。次"]);
    // 始めのかっこは行の最後に残らない。
    assert_eq!(wrapped("図面「甲」", 4.2), ["図面", "「甲」"]);
    // 異体字セレクタは、前の字から離れない。
    assert_eq!(
        wrapped("葛\u{E0100}葛\u{E0100}", 1.5),
        ["葛\u{E0100}", "葛\u{E0100}"]
    );
}

#[test]
fn a_width_too_small_for_one_character_still_places_one_per_line() {
    assert_eq!(wrapped("図面 AB", 0.1), ["図", "面", "A", "B"]);
    // 分けられる所が無い長い語は、幅を超えた所で切る。
    let cut = wrapped("ABCDEFGH", 2.5);
    assert!(cut.len() > 1 && cut.concat() == "ABCDEFGH");
    // 禁則の文字ばかりでも止まらない。
    assert_eq!(wrapped("。。。", 0.1).concat(), "。。。");
}

#[test]
fn wrapped_lines_fit_and_lose_only_spaces() {
    let content =
        "ymcad の図面に、文字（日本語 and English words）を置く。「折り返し」の幅は 0.1 刻み。";
    let solid = |s: &str| s.replace(' ', "");
    for tenths in 14..200 {
        let width = f64::from(tenths) / 10.0;
        let t = Text {
            wrap_width: Some(width),
            ..text(content)
        };
        let layout = t.layout();
        let joined: String = layout.lines.iter().map(|l| l.text).collect();
        assert_eq!(solid(&joined), solid(content));
        for l in &layout.lines {
            assert!(
                l.width <= width + EPS,
                "幅 {width} で「{}」がはみ出す",
                l.text
            );
            let advance: f64 = l.text.chars().map(|c| font::glyph(c).advance()).sum();
            assert!(eq_len(l.width, advance));
        }
    }
}

#[test]
fn moving_rotating_and_scaling_carry_every_stroke() {
    let center = Point2::new(3.0, 4.0);
    for t in variety() {
        let v = Vec2::new(5.0, -2.0);
        assert!(same_strokes(&t, &t.translated(v), |p| p + v));
        let turned = t.rotated(center, 0.7);
        assert!(same_strokes(&t, &turned, |p| center + (p - center).rotated(0.7)));
        for factor in [2.5, 0.3, -1.5] {
            let scaled = t.scaled(center, factor);
            assert_eq!(lines(&scaled), lines(&t), "行の分かれ方は変わらない");
            assert!(same_strokes(&t, &scaled, |p| center + (p - center) * factor));
        }
    }
}

#[test]
fn a_mirrored_text_takes_the_mirrored_place_without_flipping_the_letters() {
    let axes = [
        Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0)),
        Line::new(Point2::new(5.0, 0.0), Point2::new(5.0, 1.0)),
        Line::new(Point2::new(1.0, 2.0), Point2::new(-4.0, 9.0)),
    ];
    // 折れ線がどちら回りに曲がるか。裏返ると符号が変わる。
    let turning = |t: &Text| -> f64 {
        let strokes = t.strokes();
        let turns = strokes.iter().flat_map(|s| s.windows(3));
        turns.map(|w| (w[1] - w[0]).cross(w[2] - w[1])).sum()
    };
    for t in variety() {
        for axis in &axes {
            let reflect = |p: Point2| {
                let foot = axis.point_at(axis.closest_param(p));
                foot + (foot - p)
            };
            let expected = t.frame().map(reflect);
            let m = t.mirrored(axis);
            assert!(same_place(m.frame(), expected), "{t:?}");
            assert!(
                (turning(&m) - turning(&t)).abs() < 0.000_001,
                "字が裏返った"
            );

            let readable = m.upright();
            assert!(readable.is_upright());
            assert!(same_place(readable.frame(), expected), "{t:?}");

            // もう一度鏡像にすると元に戻る。
            let back = m.mirrored(axis);
            assert!(eq_angle(back.rotation, t.rotation) && back.align == t.align);
            assert!(same_strokes(&back, &t, |p| p));
        }
    }
}

#[test]
fn a_single_line_keeps_its_strokes_when_turned_upright_twice() {
    for t in variety() {
        assert!(same_strokes(&t.turned().turned(), &t, |p| p));
        if t.is_upright() {
            assert_eq!(t.upright(), t);
        }
    }
}

#[test]
fn readable_directions_are_right_half_and_straight_up() {
    let upright = |rotation: f64| {
        Text {
            rotation,
            ..text("A")
        }
        .is_upright()
    };
    for a in [0.0, FRAC_PI_4, FRAC_PI_2, -FRAC_PI_4, TAU, TAU + FRAC_PI_2] {
        assert!(upright(a), "{a}");
    }
    for a in [
        -FRAC_PI_2,
        PI,
        -PI,
        FRAC_PI_2 + 0.01,
        -FRAC_PI_2 - 0.01,
        3.0 * FRAC_PI_2,
    ] {
        assert!(!upright(a), "{a}");
    }
}

#[test]
fn picking_reaches_the_letters_and_the_space_around_them() {
    let t = Text {
        position: Point2::new(10.0, 10.0),
        height: 4.0,
        ..text("H H")
    };
    // 線の上は 0、枠の中の余白は高さの 4 分の 1、枠の外はそこから離れたぶんだけ遠い。
    let on_line = t.strokes()[0][0];
    assert!(eq_len(t.dist_to(on_line), 0.0));
    let [bl, br, tr, _] = t.frame();
    let blank = Line::new(bl, tr).midpoint();
    assert!(eq_len(t.dist_to(blank), 1.0));
    assert!(eq_len(t.dist_to(br + Vec2::new(3.0, -4.0)), 6.0));
}

#[test]
fn a_shape_that_could_not_be_seen_or_measured_is_refused() {
    let good = text("字");
    assert!(good.validate().is_ok());
    let bad = [
        Text {
            height: 0.0,
            ..good.clone()
        },
        Text {
            height: -1.0,
            ..good.clone()
        },
        Text {
            height: f64::NAN,
            ..good.clone()
        },
        Text {
            height: 0.5 * EPS,
            ..good.clone()
        },
        Text {
            height: f64::MAX,
            ..good.clone()
        },
        Text {
            rotation: f64::INFINITY,
            ..good.clone()
        },
        Text {
            position: Point2::new(f64::NAN, 0.0),
            ..good.clone()
        },
        Text {
            width_factor: 0.0,
            ..good.clone()
        },
        Text {
            line_spacing: -1.0,
            ..good.clone()
        },
        Text {
            wrap_width: Some(0.0),
            ..good.clone()
        },
        Text {
            wrap_width: Some(f64::NAN),
            ..good.clone()
        },
        text(""),
        text(" \n\u{3000}\u{200B}"),
        text("a\tb"),
        text("a\r\nb"),
    ];
    for t in bad {
        assert!(t.validate().is_err(), "{t:?} が通った");
    }
    // フォントに無い文字は四角が見えるので、図形になる。
    assert!(text("\u{1F600}").validate().is_ok());
}

/// 画面に描く線は、字の線からほとんど離れない（1 画素。小さい字は 1.2 画素）。粗く見るほど点は減る。読めない大きさなら行ごとに 1 本。
#[test]
fn visible_strokes_follow_the_letters_within_a_pixel() {
    let text = Text::new(Point2::new(3.0, 4.0), 10.0, "図面の設計 R\n\n8");
    let count = |px: f64| {
        let mut points = 0;
        text.for_each_visible_stroke(px, |stroke| points += stroke.len());
        points
    };
    let all: usize = text.strokes().iter().map(Vec::len).sum();
    for (px, max) in [(0.1, 0.1), (1.0, 1.0), (2.0, 2.4), (2.4, 2.88)] {
        let mut visible = Vec::new();
        text.for_each_visible_stroke(px, |stroke| visible.push(stroke.to_vec()));
        assert_eq!(visible.len(), text.strokes().len());
        for (seen, stroke) in visible.iter().zip(text.strokes()) {
            for p in &stroke {
                let lines = seen.windows(2).map(|w| Line::new(w[0], w[1]).dist_to(*p));
                assert!(lines.fold(f64::INFINITY, f64::min) < max, "{px}");
            }
        }
    }
    assert!(count(0.01) == all && count(1.0) < count(0.1) && count(2.0) < count(1.0));
    // 高さ 10 は、1 画素が 10/4 を超えると読めない。
    assert!(text.is_readable_at(2.4) && !text.is_readable_at(2.6));
    assert_eq!(count(2.6), 4);
}

/// 中身は 10 万字まで。いちばん行の多い形（改行だけが続く・1 字ごとに折り返す）でも、範囲が求まる。
#[test]
fn the_longest_content_is_laid_out() {
    let blank = format!("あ{}い", "\n".repeat(Text::MAX_CHARS - 2));
    let narrow = Text {
        // 1 字も入らない幅。
        wrap_width: Some(f64::MIN_POSITIVE),
        ..text(&"漢".repeat(Text::MAX_CHARS))
    };
    for (longest, rows) in [
        (text(&blank), Text::MAX_CHARS - 1),
        (narrow, Text::MAX_CHARS),
    ] {
        longest.validate().unwrap();
        assert_eq!(longest.layout().lines.len(), rows);
        let too_long = Text {
            content: format!("{}x", longest.content),
            ..longest
        };
        let refused = too_long.validate().unwrap_err().to_string();
        assert!(refused.contains("長すぎます"), "{refused}");
    }
}

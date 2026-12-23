// Draws the launcher's own pictures: the background (quartz crystals in a dune sea at night) and the icon (the
// crystals alone, or on a tile for the Dock). Nothing in them comes from a game. build.sh compiles and runs this:
//   artwork background <file.png> <width> <height> <scale>
//   artwork icon <file.png> <pixels>      the crystals on a transparent ground
//   artwork tile <file.png> <pixels>      the app icon: the same on a night-blue tile
import AppKit

typealias P = CGPoint

func rgb(_ hex: UInt32, _ a: CGFloat = 1) -> CGColor {
    CGColor(srgbRed: CGFloat(hex >> 16 & 255) / 255, green: CGFloat(hex >> 8 & 255) / 255,
            blue: CGFloat(hex & 255) / 255, alpha: a)
}

/// The same numbers at every build, so the picture never changes by itself.
struct Dice {
    var state: UInt64
    mutating func next() -> CGFloat {
        state = state &* 6364136223846793005 &+ 1442695040888963407
        return CGFloat((state >> 33) & 0xFFFFFF) / CGFloat(0xFFFFFF)
    }
}

final class Canvas {
    let c: CGContext
    let space = CGColorSpace(name: CGColorSpace.sRGB)!

    init(width: Int, height: Int) {
        c = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        c.setAllowsAntialiasing(true)
    }

    func gradient(_ stops: [(CGFloat, CGColor)]) -> CGGradient {
        CGGradient(colorsSpace: space, colors: stops.map(\.1) as CFArray, locations: stops.map(\.0))!
    }

    func fill(_ path: CGPath, _ stops: [(CGFloat, CGColor)], from a: P, to b: P) {
        c.saveGState()
        c.addPath(path); c.clip()
        c.drawLinearGradient(gradient(stops), start: a, end: b,
                             options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
        c.restoreGState()
    }

    func glow(_ at: P, _ radius: CGFloat, _ stops: [(CGFloat, CGColor)], add: Bool = true) {
        c.saveGState()
        if add { c.setBlendMode(.plusLighter) }
        c.drawRadialGradient(gradient(stops), startCenter: at, startRadius: 0, endCenter: at, endRadius: radius, options: [])
        c.restoreGState()
    }

    func write(_ file: String) {
        let rep = NSBitmapImageRep(cgImage: c.makeImage()!)
        try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: file))
    }
}

func polygon(_ points: [P]) -> CGPath {
    let p = CGMutablePath(); p.addLines(between: points); p.closeSubpath(); return p
}

/// A quartz crystal: a six-sided column, three sides of it seen, under a point of three facets.
struct Crystal {
    var foot: P, lean: CGFloat, half: CGFloat, length: CGFloat
    /// 0 the pale one in front, 1 pink, 2 violet
    var tone: Int

    func at(_ x: CGFloat, _ y: CGFloat) -> P {
        let (s, k) = (sin(lean), cos(lean)), (u, v) = (x * half, y * length)
        return P(x: foot.x + u * k + v * s, y: foot.y - u * s + v * k)
    }

    func draw(_ g: Canvas) {
        // colour of each side: foot, shoulder; the light comes from the lower right
        let tones: [[(UInt32, UInt32)]] = [
            [(0x7A2C8C, 0xC94FA0), (0xF0507F, 0xFFB08A), (0xFFB040, 0xFFE9B8)],
            [(0x4A1A73, 0x8A3AA6), (0xA63A93, 0xF56A9A), (0xE8557A, 0xFFB56E)],
            [(0x33135C, 0x5E2C93), (0x5B2A90, 0xA45CC4), (0x9A4AA8, 0xE79AC0)],
        ]
        let points: [UInt32] = tone == 0 ? [0xF08CC0, 0xFFE3C9, 0xFFF9EC] : tone == 1 ? [0xC060C0, 0xFFA5B5, 0xFFDCA0]
            : [0x8D55BE, 0xCB92DE, 0xF9C6D8]
        let edge: [CGFloat] = [-1, -0.38, 0.44, 1], shoulder: [CGFloat] = [0.76, 0.69, 0.71, 0.79]
        let tip = at(0.1, 1)
        for i in 0..<3 {
            let side = polygon([at(edge[i], 0), at(edge[i + 1], 0), at(edge[i + 1], shoulder[i + 1]), at(edge[i], shoulder[i])])
            let (low, high) = tones[tone][i]
            g.fill(side, [(0, rgb(low)), (1, rgb(high))], from: at(0, 0), to: at(0, 0.75))
            let facet = polygon([at(edge[i], shoulder[i]), at(edge[i + 1], shoulder[i + 1]), tip])
            g.fill(facet, [(0, rgb(high)), (1, rgb(points[i]))], from: at(0, 0.66), to: at(0.1, 1))
        }
        // planes inside the stone
        g.c.saveGState()
        g.c.addPath(outline); g.c.clip()
        g.c.setFillColor(rgb(0xFFFFFF, 0.13))
        g.c.addPath(polygon([at(-0.38, 0.12), at(0.44, 0.34), at(0.44, 0.52), at(-0.38, 0.27)])); g.c.fillPath()
        g.c.setFillColor(rgb(0x2A0845, 0.20))
        g.c.addPath(polygon([at(-1, 0.30), at(-0.38, 0.44), at(-0.38, 0.62), at(-1, 0.50)])); g.c.fillPath()
        g.c.setFillColor(rgb(0xFFFFFF, 0.22))
        g.c.addPath(polygon([at(0.44, 0.40), at(1, 0.50), at(1, 0.56), at(0.44, 0.45)])); g.c.fillPath()
        g.c.restoreGState()
        // lit edges
        g.c.setLineJoin(.round); g.c.setLineCap(.round)
        for (i, alpha) in [(1, 0.55), (2, 0.85)] as [(Int, CGFloat)] {
            g.c.setStrokeColor(rgb(0xFFF4EA, alpha * (tone == 0 ? 1 : 0.6))); g.c.setLineWidth(max(0.6, half * 0.028))
            g.c.addLines(between: [at(edge[i], 0.02), at(edge[i], shoulder[i]), tip]); g.c.strokePath()
        }
        g.c.setStrokeColor(rgb(0xFFF4EA, tone == 0 ? 0.6 : 0.3)); g.c.setLineWidth(max(0.5, half * 0.02))
        g.c.addLines(between: (0..<4).map { at(edge[$0], shoulder[$0]) }); g.c.strokePath()
    }

    var outline: CGPath { polygon([at(-1, 0), at(1, 0), at(1, 0.79), at(0.1, 1), at(-1, 0.76)]) }
}

/// The group both pictures share, on a foot 1 wide per `unit`; back to front.
func cluster(_ x: CGFloat, _ y: CGFloat, _ unit: CGFloat) -> [Crystal] {
    func one(_ dx: CGFloat, _ dy: CGFloat, _ lean: CGFloat, _ half: CGFloat, _ length: CGFloat, _ tone: Int) -> Crystal {
        Crystal(foot: P(x: x + dx * unit, y: y + dy * unit), lean: lean, half: half * unit, length: length * unit, tone: tone)
    }
    return [one(-0.13, 0.03, -0.30, 0.105, 0.66, 2), one(0.15, 0.03, 0.34, 0.100, 0.62, 2),
            one(0.00, 0.00, 0.03, 0.155, 0.97, 0),
            one(-0.17, -0.01, -0.56, 0.080, 0.40, 1), one(0.17, -0.01, 0.62, 0.075, 0.36, 1)]
}

func background(_ file: String, _ w: CGFloat, _ h: CGFloat, _ scale: CGFloat) {
    let g = Canvas(width: Int(w * scale), height: Int(h * scale))
    let c = g.c
    c.scaleBy(x: scale, y: scale)
    var dice = Dice(state: 2026)
    let all = CGRect(x: 0, y: 0, width: w, height: h)

    // sky, from a deep blue down to a thin warm horizon
    let horizon = h * 0.36
    g.fill(CGPath(rect: all, transform: nil),
           [(0, rgb(0xF6C9A0)), (0.08, rgb(0xB98BB0)), (0.24, rgb(0x4F6FA8)), (0.55, rgb(0x1F3A78)), (1, rgb(0x0B1238))],
           from: P(x: 0, y: horizon - 6), to: P(x: 0, y: h))
    for _ in 0..<230 {
        let (x, t, big) = (dice.next() * w, dice.next(), dice.next())
        let y = horizon + (h - horizon) * (0.30 + 0.70 * t)
        let r = 0.35 + big * big * big * 1.0
        c.setFillColor(rgb(0xFFF4EA, 0.18 + 0.6 * t * dice.next()))
        c.fillEllipse(in: CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r))
    }
    let stand = P(x: w * 0.735, y: h * 0.215)
    g.glow(P(x: stand.x, y: horizon + h * 0.05), w * 0.42, [(0, rgb(0xFFB48A, 0.42)), (0.4, rgb(0x8C6AA8, 0.18)), (1, rgb(0x4F6FA8, 0))])

    // dunes, far to near: a lit slope, and the lee slope in shadow under a sharp crest
    func ridge(_ points: [(CGFloat, CGFloat)]) -> CGMutablePath {
        let q = points.map { P(x: $0.0 * w, y: $0.1 * h) }
        let p = CGMutablePath(); p.move(to: q[0])
        for i in 0..<(q.count - 1) {
            let (a, b) = (q[max(i - 1, 0)], q[i]), (d, e) = (q[i + 1], q[min(i + 2, q.count - 1)])
            p.addCurve(to: d, control1: P(x: b.x + (d.x - a.x) / 6, y: b.y + (d.y - a.y) / 6),
                       control2: P(x: d.x - (e.x - b.x) / 6, y: d.y - (e.y - b.y) / 6))
        }
        return p
    }
    func ground(_ line: CGMutablePath) -> CGPath {
        line.addLine(to: P(x: w * 1.05, y: -5)); line.addLine(to: P(x: -w * 0.05, y: -5)); line.closeSubpath(); return line
    }
    g.fill(ground(ridge([(-0.05, 0.37), (0.12, 0.405), (0.27, 0.372), (0.44, 0.40), (0.62, 0.365), (0.83, 0.41), (1.05, 0.38)])),
           [(0, rgb(0x8E76B4)), (1, rgb(0x4B4A92))], from: P(x: 0, y: h * 0.41), to: P(x: 0, y: h * 0.27))
    g.fill(ground(ridge([(-0.05, 0.30), (0.10, 0.315), (0.30, 0.375), (0.42, 0.335), (0.58, 0.30), (0.80, 0.335), (1.05, 0.31)])),
           [(0, rgb(0xD98C9C)), (0.5, rgb(0x7F5299)), (1, rgb(0x3A2A78))], from: P(x: w * 0.55, y: h * 0.36), to: P(x: w * 0.30, y: h * 0.10))
    let lee = CGMutablePath()
    lee.move(to: P(x: w * 0.30, y: h * 0.375))
    lee.addCurve(to: P(x: w * 0.16, y: h * 0.12), control1: P(x: w * 0.27, y: h * 0.29), control2: P(x: w * 0.29, y: h * 0.20))
    lee.addLine(to: P(x: -w * 0.05, y: h * 0.10)); lee.addLine(to: P(x: -w * 0.05, y: h * 0.30))
    lee.addCurve(to: P(x: w * 0.30, y: h * 0.375), control1: P(x: w * 0.08, y: h * 0.30), control2: P(x: w * 0.20, y: h * 0.372))
    g.fill(lee, [(0, rgb(0x40408C)), (1, rgb(0x1E1B58))], from: P(x: w * 0.2, y: h * 0.37), to: P(x: w * 0.05, y: h * 0.10))

    // the crystals, with their light on the sand around them
    g.fill(ground(ridge([(-0.05, 0.15), (0.14, 0.165), (0.34, 0.20), (0.55, 0.245), (0.73, 0.262), (0.90, 0.235), (1.05, 0.20)])),
           [(0, rgb(0xF59A83)), (0.35, rgb(0xB5508F)), (1, rgb(0x3A1764))], from: P(x: w * 0.80, y: h * 0.27), to: P(x: w * 0.36, y: -h * 0.06))
    g.glow(P(x: stand.x, y: stand.y + h * 0.30), h * 0.62, [(0, rgb(0xFFC0A0, 0.30)), (0.5, rgb(0xC87AA0, 0.10)), (1, rgb(0x7D3C9E, 0))])
    for crystal in cluster(stand.x, stand.y, h * 0.66) { crystal.draw(g) }

    // sand in front of their feet, then the near dune
    let front = ridge([(-0.05, 0.10), (0.20, 0.13), (0.45, 0.185), (0.62, 0.222), (0.735, 0.236), (0.86, 0.215), (1.05, 0.165)])
    g.fill(ground(front), [(0, rgb(0xF7B184)), (0.24, rgb(0xCE7088)), (0.6, rgb(0x70408F)), (1, rgb(0x231250))],
           from: P(x: w * 0.76, y: h * 0.25), to: P(x: w * 0.42, y: -h * 0.16))
    g.glow(P(x: stand.x, y: stand.y - h * 0.01), w * 0.15, [(0, rgb(0xFFD9A8, 0.20)), (1, rgb(0xFF9A7A, 0))])
    g.fill(ground(ridge([(-0.05, 0.205), (0.10, 0.185), (0.26, 0.115), (0.46, 0.055), (0.70, 0.02), (1.05, -0.02)])),
           [(0, rgb(0x4A1F78)), (1, rgb(0x1B0A38))], from: P(x: w * 0.2, y: h * 0.2), to: P(x: w * 0.1, y: 0))
    c.setStrokeColor(rgb(0xF08AA0, 0.55)); c.setLineWidth(1.1)
    c.addPath(ridge([(-0.05, 0.205), (0.10, 0.185), (0.26, 0.115), (0.46, 0.055), (0.70, 0.02), (1.05, -0.02)])); c.strokePath()

    // grains: sand on the ground, a few lit ones in the air
    for _ in 0..<5200 {
        let (x, y) = (dice.next() * w, dice.next() * h * 0.25)
        c.setFillColor(rgb(dice.next() > 0.5 ? 0xFFE9D0 : 0x1B0A38, 0.05 + 0.09 * dice.next()))
        c.fill(CGRect(x: x, y: y, width: 0.8, height: 0.8))
    }
    for _ in 0..<46 {
        let (a, d) = (dice.next() * 2 * .pi, h * (0.08 + 0.42 * dice.next()))
        let (at, r) = (P(x: stand.x + cos(a) * d * 1.3, y: stand.y + h * 0.30 + sin(a) * d * 0.8), 0.5 + 1.1 * dice.next())
        if at.y < horizon * 0.8 { continue }
        g.glow(at, r * 3.2, [(0, rgb(0xFFE3B8, 0.8)), (0.3, rgb(0xFFC890, 0.35)), (1, rgb(0xFFC890, 0))])
    }
    g.write(file)
}

/// macOS puts an icon that is not a rounded tile onto a grey one, so the app's icon brings its own: Apple's grid, a
/// tile of 824 in 1024.
func tile(_ file: String, _ pixels: Int) {
    let g = Canvas(width: pixels, height: pixels)
    let u = CGFloat(pixels) / 1024
    g.c.scaleBy(x: u, y: u)
    let box = CGRect(x: 100, y: 100, width: 824, height: 824)
    let shape = NSBezierPath(roundedRect: box, xRadius: 186, yRadius: 186).cgPath
    g.c.addPath(shape); g.c.clip()
    g.fill(shape, [(0, rgb(0x8C7CB8)), (0.16, rgb(0x4F6FA8)), (0.5, rgb(0x1F3A78)), (1, rgb(0x0B1238))],
           from: P(x: 0, y: 250), to: P(x: 0, y: 924))
    var dice = Dice(state: 7)
    for _ in 0..<70 {
        let (x, y, big) = (100 + dice.next() * 824, 430 + dice.next() * 480, dice.next())
        let r = 1.6 + big * big * 4
        g.c.setFillColor(rgb(0xFFF4EA, 0.25 + 0.6 * dice.next()))
        g.c.fillEllipse(in: CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r))
    }
    g.glow(P(x: 512, y: 480), 430, [(0, rgb(0xFFB48A, 0.45)), (0.5, rgb(0x8C6AA8, 0.18)), (1, rgb(0x4F6FA8, 0))])
    func dune(_ a: CGFloat, _ top: CGFloat, _ b: CGFloat, _ stops: [(CGFloat, CGColor)]) {
        let p = CGMutablePath()
        p.move(to: P(x: 90, y: a))
        p.addCurve(to: P(x: 934, y: b), control1: P(x: 340, y: top), control2: P(x: 640, y: top + 20))
        p.addLine(to: P(x: 934, y: 90)); p.addLine(to: P(x: 90, y: 90)); p.closeSubpath()
        g.fill(p, stops, from: P(x: 700, y: 340), to: P(x: 180, y: 110))
    }
    dune(330, 400, 350, [(0, rgb(0xA8779F)), (1, rgb(0x3A2A78))])
    for crystal in cluster(512, 252, 640) { crystal.draw(g) }
    dune(215, 300, 235, [(0, rgb(0xF7B184)), (0.45, rgb(0xCE7088)), (1, rgb(0x5A2F86))])
    g.write(file)
}

func icon(_ file: String, _ pixels: Int) {
    let g = Canvas(width: pixels, height: pixels)
    let s = CGFloat(pixels)
    // one chiselled cut under all of them, instead of five loose feet
    let cut = [(-0.1, 1.1), (-0.1, 0.33), (0.20, 0.17), (0.375, 0.055), (0.60, 0.04), (0.80, 0.17), (1.1, 0.35), (1.1, 1.1)]
    g.c.addPath(polygon(cut.map { P(x: $0.0 * s, y: $0.1 * s) })); g.c.clip()
    func one(_ x: CGFloat, _ y: CGFloat, _ lean: CGFloat, _ half: CGFloat, _ length: CGFloat, _ tone: Int) -> Crystal {
        Crystal(foot: P(x: x * s, y: y * s), lean: lean, half: half * s, length: length * s, tone: tone)
    }
    for crystal in [one(0.40, 0.02, -0.33, 0.100, 0.72, 2), one(0.585, 0.02, 0.36, 0.096, 0.68, 2),
                    one(0.49, -0.02, 0.03, 0.142, 0.99, 0),
                    one(0.42, -0.02, -0.66, 0.080, 0.50, 1), one(0.575, -0.02, 0.70, 0.076, 0.46, 1)] { crystal.draw(g) }
    g.write(file)
}

let a = CommandLine.arguments
switch (a.count > 1 ? a[1] : "", a.count) {
case ("background", 6): background(a[2], CGFloat(Double(a[3])!), CGFloat(Double(a[4])!), CGFloat(Double(a[5])!))
case ("icon", 4): icon(a[2], Int(a[3])!)
case ("tile", 4): tile(a[2], Int(a[3])!)
default: print("usage: artwork background <png> <width> <height> <scale> | artwork icon|tile <png> <pixels>"); exit(2)
}

// Draws the app icon: three usage bars, like the menu-bar icon, on a dark rounded square.
// Usage: swift scripts/make-icon.swift assets/AppIcon.icns
import AppKit

let out = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "assets/AppIcon.icns"
let iconset = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("AppIcon.iconset")
try? FileManager.default.removeItem(at: iconset)
try! FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)

func draw(px: Int) -> Data {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px,
                               bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let s = CGFloat(px) / 1024

    // Apple's grid: an 824pt rounded square centred in 1024, radius ~185.
    let tile = NSRect(x: 100 * s, y: 100 * s, width: 824 * s, height: 824 * s)
    let shape = NSBezierPath(roundedRect: tile, xRadius: 185 * s, yRadius: 185 * s)
    NSGradient(starting: NSColor(srgbRed: 0.20, green: 0.21, blue: 0.24, alpha: 1),
               ending: NSColor(srgbRed: 0.09, green: 0.09, blue: 0.11, alpha: 1))!
        .draw(in: shape, angle: -90)

    // Three bars: track plus fill, green / orange / red.
    let bars: [(CGFloat, NSColor)] = [
        (0.38, NSColor(srgbRed: 0.20, green: 0.78, blue: 0.35, alpha: 1)),
        (0.72, NSColor(srgbRed: 1.00, green: 0.62, blue: 0.04, alpha: 1)),
        (0.93, NSColor(srgbRed: 1.00, green: 0.23, blue: 0.19, alpha: 1)),
    ]
    let w: CGFloat = 128 * s, gap: CGFloat = 76 * s
    let bottom: CGFloat = 270 * s, height: CGFloat = 484 * s
    var x = (1024 * s - (3 * w + 2 * gap)) / 2
    for (fill, color) in bars {
        let track = NSRect(x: x, y: bottom, width: w, height: height)
        NSColor(white: 1, alpha: 0.12).setFill()
        NSBezierPath(roundedRect: track, xRadius: w / 2, yRadius: w / 2).fill()
        let filled = NSRect(x: x, y: bottom, width: w, height: max(w, height * fill))
        color.setFill()
        NSBezierPath(roundedRect: filled, xRadius: w / 2, yRadius: w / 2).fill()
        x += w + gap
    }
    return rep.representation(using: .png, properties: [:])!
}

for base in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let name = scale == 1 ? "icon_\(base)x\(base).png" : "icon_\(base)x\(base)@2x.png"
        try! draw(px: base * scale).write(to: iconset.appendingPathComponent(name))
    }
}
let p = Process()
p.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
p.arguments = ["-c", "icns", iconset.path, "-o", out]
try! p.run()
p.waitUntilExit()
exit(p.terminationStatus)

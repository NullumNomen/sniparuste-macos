// Renders assets/app.svg to assets/app.icns. Run after changing an SVG:
//   swift scripts/icon.swift
import AppKit

let svg = (name: "assets/app.svg", small: "assets/app-small.svg")
let set = NSTemporaryDirectory() + "sniparuste.iconset"
try? FileManager.default.removeItem(atPath: set)
try! FileManager.default.createDirectory(atPath: set, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let px = size * scale
        let image = NSImage(contentsOfFile: px <= 24 ? svg.small : svg.name)!
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
                                   samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                   colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
        // The tile fills 240 of 256 in the drawing, but 824 of 1024 in Mac icons.
        let side = CGFloat(px) * (824.0 / 1024.0) / (240.0 / 256.0)
        let at = (CGFloat(px) - side) / 2
        image.draw(in: NSRect(x: at, y: at, width: side, height: side))
        let name = "icon_\(size)x\(size)" + (scale == 2 ? "@2x" : "") + ".png"
        try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: set + "/" + name))
    }
}
let p = Process()
p.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
p.arguments = ["-c", "icns", set, "-o", "assets/app.icns"]
try! p.run()
p.waitUntilExit()
exit(p.terminationStatus)

import AppKit

// Run from the repository root. Uses only macOS system frameworks.
let root = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let source = NSImage(contentsOf: root.appendingPathComponent("packaging/branding/krumen-artwork.png"))!
let output = root.appendingPathComponent("packaging/branding")
func save(_ size: NSSize, to path: URL, draw: () -> Void) throws {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height), bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
    draw()
    NSGraphicsContext.restoreGraphicsState()
    try bitmap.representation(using: .png, properties: [:])!.write(to: path)
}
func icon(_ rect: NSRect) {
    NSGraphicsContext.saveGraphicsState()
    NSBezierPath(roundedRect: rect, xRadius: rect.width * 0.25, yRadius: rect.height * 0.25).addClip()
    // Remove the presentation backdrop; keep the approved tile and its relief.
    source.draw(in: rect, from: NSRect(x: 30, y: 38, width: 572, height: 572), operation: .sourceOver, fraction: 1)
    NSGraphicsContext.restoreGraphicsState()
}
let iconset = output.appendingPathComponent("Krumen.iconset")
try FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let pixels = CGFloat(size * scale)
        let suffix = scale == 2 ? "@2x" : ""
        try save(NSSize(width: pixels, height: pixels), to: iconset.appendingPathComponent("icon_\(size)x\(size)\(suffix).png")) {
            icon(NSRect(x: 0, y: 0, width: pixels, height: pixels))
        }
    }
}
try save(NSSize(width: 1600, height: 600), to: output.appendingPathComponent("krumen-readme.png")) {
    NSColor(calibratedRed: 0.96, green: 0.95, blue: 0.92, alpha: 1).setFill()
    NSBezierPath(rect: NSRect(x: 0, y: 0, width: 1600, height: 600)).fill()
    icon(NSRect(x: 90, y: 85, width: 430, height: 430))
    ("Krumen" as NSString).draw(at: NSPoint(x: 610, y: 280), withAttributes: [.font: NSFont(name: "AvenirNext-Bold", size: 132)!, .foregroundColor: NSColor(calibratedRed: 0.20, green: 0.24, blue: 0.19, alpha: 1)])
    ("Many traces. Your traces." as NSString).draw(at: NSPoint(x: 618, y: 212), withAttributes: [.font: NSFont(name: "AvenirNext-Medium", size: 40)!, .foregroundColor: NSColor(calibratedRed: 0.42, green: 0.45, blue: 0.38, alpha: 1)])
}
// Compile the complete standard and Retina representation set with macOS.
let compiler = Process()
compiler.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
compiler.arguments = ["-c", "icns", iconset.path, "-o", output.appendingPathComponent("Krumen.icns").path]
try compiler.run()
compiler.waitUntilExit()
if compiler.terminationStatus != 0 {
    throw NSError(domain: "KrumenBranding", code: Int(compiler.terminationStatus), userInfo: [NSLocalizedDescriptionKey: "Native icon compilation failed"])
}

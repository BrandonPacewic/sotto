// Draws the app's icon: swift packaging/macos/icon.swift <folder for the .iconset>
import AppKit

let folder = CommandLine.arguments[1]
func draw(_ size: Int, _ name: String) {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let u = CGFloat(size) / 1024
    // Apple's grid: a tile of 824 in the middle of 1024
    let tile = NSBezierPath(
        roundedRect: NSRect(x: 100 * u, y: 100 * u, width: 824 * u, height: 824 * u), xRadius: 186 * u, yRadius: 186 * u)
    NSGradient(
        starting: NSColor(red: 0.16, green: 0.17, blue: 0.20, alpha: 1),
        ending: NSColor(red: 0.06, green: 0.063, blue: 0.07, alpha: 1))!.draw(in: tile, angle: -90)
    NSColor(red: 0.949, green: 0.722, blue: 0.294, alpha: 1).setFill()
    for (x, height) in [(292, 190), (462, 440), (632, 280)] as [(CGFloat, CGFloat)] {
        NSBezierPath(
            roundedRect: NSRect(x: x * u, y: (512 - height / 2) * u, width: 100 * u, height: height * u),
            xRadius: 50 * u, yRadius: 50 * u).fill()
    }
    try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: "\(folder)/\(name).png"))
}
for s in [16, 32, 128, 256, 512] {
    draw(s, "icon_\(s)x\(s)")
    draw(s * 2, "icon_\(s)x\(s)@2x")
}

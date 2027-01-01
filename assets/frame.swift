// Puts the window's corners and buttons, which macOS draws, around the pixels Sotto draws.
import AppKit

let data = [UInt8](try! Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])))
func number(_ at: Int) -> Int { (0..<4).reduce(0) { $0 | Int(data[at + $1]) << (8 * $1) } }
let (w, h) = (number(0), number(4))
let pixels = Data(data[8...])
let image = CGImage(
    width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
    space: CGColorSpace(name: CGColorSpace.sRGB)!,
    bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
    provider: CGDataProvider(data: pixels as CFData)!, decode: nil, shouldInterpolate: false, intent: .defaultIntent)!
let context = CGContext(
    data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: image.colorSpace!,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
// Two pixels to a point
let scale = CGFloat(w) / 1240
let bounds = CGRect(x: 0, y: 0, width: w, height: h)
context.addPath(CGPath(roundedRect: bounds, cornerWidth: 12 * scale, cornerHeight: 12 * scale, transform: nil))
context.clip()
context.draw(image, in: bounds)
for (i, color) in [(0xFF, 0x5F, 0x57), (0xFE, 0xBC, 0x2E), (0x28, 0xC8, 0x40)].enumerated() {
    context.setFillColor(red: CGFloat(color.0) / 255, green: CGFloat(color.1) / 255, blue: CGFloat(color.2) / 255, alpha: 1)
    let x = (CGFloat(16 + 23 * i) - 7) * scale
    context.fillEllipse(in: CGRect(x: x, y: CGFloat(h) - (16 + 7) * scale, width: 14 * scale, height: 14 * scale))
}
let png = NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
try! png.write(to: URL(fileURLWithPath: CommandLine.arguments[2]))

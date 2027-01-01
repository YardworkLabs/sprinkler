// Saves Azahar's two screens at their native size from a capture of its window.
//   azahar-capture <pid> <dir>                 exit 0 once the window shows the screens, else 3
//   azahar-capture <pid> <dir> <out-prefix>    writes <out-prefix>-top.png (400x240) and -bottom.png (320x240)
// run-azahar.sh gives Azahar a magenta background in the default layout, so everything in the render
// area that is not magenta belongs to the screens. <dir> holds the window capture.
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

func fail(_ message: String, code: Int32 = 1) -> Never {
    FileHandle.standardError.write(Data("azahar-capture: \(message)\n".utf8))
    exit(code)
}

let args = CommandLine.arguments
guard args.count == 3 || args.count == 4, let pid = Int32(args[1]) else {
    FileHandle.standardError.write(Data("usage: azahar-capture <pid> <dir> [<out-prefix>]\n".utf8))
    exit(2)
}
let probe = args.count == 3

func bounds(_ info: [String: Any]) -> CGRect {
    (info[kCGWindowBounds as String] as? NSDictionary).flatMap { CGRect(dictionaryRepresentation: $0) } ?? .zero
}

let windows = (CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? [])
    .filter { ($0[kCGWindowOwnerPID as String] as? Int32) == pid && ($0[kCGWindowLayer as String] as? Int) == 0 }
guard let window = windows.max(by: { bounds($0).width * bounds($0).height < bounds($1).width * bounds($1).height }),
      let windowID = window[kCGWindowNumber as String] as? Int
else { fail("process \(pid) has no window on screen", code: 3) }

let shot = args[2] + "/window-\(windowID).png"
let capture = Process()
capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
capture.arguments = ["-x", "-o", "-l\(windowID)", shot]
try capture.run()
capture.waitUntilExit()
guard capture.terminationStatus == 0,
      let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: shot) as CFURL, nil),
      let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
else { fail("screencapture could not capture window \(windowID) (Screen Recording permission?)") }

let width = image.width, height = image.height
let edge = 4
guard width > edge, height > 0 else {
    if probe { exit(3) }
    fail("the window capture is only \(width)x\(height) (\(shot))")
}
var pixels = [UInt8](repeating: 0, count: width * height * 4)
guard let context = CGContext(data: &pixels, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                              space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
else { fail("no bitmap context") }
context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))

func rgba(_ x: Int, _ y: Int) -> (UInt8, UInt8, UInt8, UInt8) {
    let i = (y * width + x) * 4
    return (pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3])
}
func magenta(_ x: Int, _ y: Int) -> Bool {
    let (r, g, b, a) = rgba(x, y)
    return a > 250 && r > 200 && g < 60 && b > 200
}
// The window's rounded corners are translucent.
func background(_ x: Int, _ y: Int) -> Bool { rgba(x, y).3 <= 250 || magenta(x, y) }

// The title bar ends where the magenta starts, at the left edge of the render area.
guard let top = (0..<height).first(where: { magenta(edge, $0) }) else {
    if probe { exit(3) }
    fail("no magenta background at the window's left edge: no frame yet, or not the default layout (\(shot))")
}
var minX = width, minY = height, maxX = -1, maxY = -1
for y in top..<height {
    for x in 0..<width where !background(x, y) {
        minX = min(minX, x); maxX = max(maxX, x); minY = min(minY, y); maxY = max(maxY, y)
    }
}
let boxWidth = Double(maxX - minX + 1), boxHeight = Double(maxY - minY + 1)
let scale = boxWidth / 400
guard maxX >= 0, abs(boxHeight - 480 * scale) <= max(4, 0.02 * boxHeight) else {
    if probe { exit(3) }
    fail("the screens measure \(Int(boxWidth))x\(Int(boxHeight)), not 400:480; is the window too small? (\(shot))")
}
try? FileManager.default.removeItem(atPath: shot)
if probe { exit(0) }
let prefix = args[3]

// Nearest pixel at each native pixel's centre: run-azahar.sh turns Azahar's linear filter off.
func save(_ name: String, x0: Double, y0: Double, w: Int, h: Int) {
    var out = [UInt8](repeating: 0, count: w * h * 4)
    for j in 0..<h {
        for i in 0..<w {
            let sx = min(width - 1, Int(x0 + (Double(i) + 0.5) * scale))
            let sy = min(height - 1, Int(y0 + (Double(j) + 0.5) * scale))
            let (r, g, b, _) = rgba(sx, sy)
            let o = (j * w + i) * 4
            out[o] = r; out[o + 1] = g; out[o + 2] = b; out[o + 3] = 255
        }
    }
    let path = prefix + "-" + name + ".png"
    guard let provider = CGDataProvider(data: Data(out) as CFData),
          let screen = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4,
                               space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                               provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent),
          let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil)
    else { fail("could not write \(path)") }
    CGImageDestinationAddImage(dest, screen, nil)
    guard CGImageDestinationFinalize(dest) else { fail("could not write \(path)") }
}
save("top", x0: Double(minX), y0: Double(minY), w: 400, h: 240)
save("bottom", x0: Double(minX) + 40 * scale, y0: Double(minY) + 240 * scale, w: 320, h: 240)

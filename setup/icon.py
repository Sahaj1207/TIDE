"""assets/tide.ico from the pictures `cargo test pictures_of_the_icon --
--ignored` draws (target/pictures/icon-*.bmp), each size drawn for itself."""
import io, os, struct
from PIL import Image

here = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def picture(n):
    data = open(f"{here}/target/pictures/icon-{n}.bmp", "rb").read()[54:]
    out = bytearray(len(data))
    for i in range(0, len(data), 4):
        b, g, r, a = data[i : i + 4]
        if a:
            out[i : i + 4] = bytes(min(255, round(c * 255 / a)) for c in (r, g, b)) + bytes([a])
    return Image.frombytes("RGBA", (n, n), bytes(out))


def main():
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    images = []
    for n in sizes:
        b = io.BytesIO()
        picture(n).save(b, "PNG", optimize=True)
        images.append(b.getvalue())
    at = 6 + 16 * len(sizes)
    head = struct.pack("<HHH", 0, 1, len(sizes))
    for n, data in zip(sizes, images):
        head += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(data), at)
        at += len(data)
    open(f"{here}/assets/tide.ico", "wb").write(head + b"".join(images))
    picture(512).save(f"{here}/assets/tide.png", optimize=True)
    print("tide.ico", at, "bytes")


if __name__ == "__main__":
    main()

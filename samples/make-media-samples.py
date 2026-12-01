#!/usr/bin/env python3
"""Writes the media samples: a photo with EXIF, audio with tags, a video.

Each is written by that format's usual tools, not by lyst's own code, so
they test lyst against what other programs produce: Pillow for the JPEG,
ffmpeg (with libmp3lame and libx264) for the rest.

    python3 -m venv /tmp/venv
    /tmp/venv/bin/pip install pillow
    /tmp/venv/bin/python samples/make-media-samples.py

The metadata is fixed; ffmpeg runs in bit-exact mode, so it doesn't stamp
its own version.
"""

import io
import subprocess
import tempfile
from pathlib import Path

from PIL import Image
from PIL.ExifTags import GPS, IFD, Base
from PIL.TiffImagePlugin import IFDRational

HERE = Path(__file__).parent


def gradient(width, height):
    img = Image.new("RGB", (width, height))
    img.putdata(
        [
            (x * 255 // width, y * 255 // height, 128)
            for y in range(height)
            for x in range(width)
        ]
    )
    return img


def dms(degrees):
    """Degrees as EXIF's degrees, minutes and seconds."""
    d = int(degrees)
    m = int((degrees - d) * 60)
    s = round(((degrees - d) * 60 - m) * 60 * 100)
    return (IFDRational(d, 1), IFDRational(m, 1), IFDRational(s, 100))


def photo():
    exif = Image.Exif()
    exif[Base.Make] = "Lyst Optics"
    exif[Base.Model] = "Sample One"
    exif[Base.Software] = "make-media-samples.py"
    exif[Base.DateTime] = "2024:03:04 10:22:31"
    exif[Base.Orientation] = 1
    sub = exif.get_ifd(IFD.Exif)
    sub[Base.DateTimeOriginal] = "2024:03:04 10:22:31"
    sub[Base.ExposureTime] = IFDRational(1, 250)
    sub[Base.FNumber] = IFDRational(28, 10)
    sub[Base.ISOSpeedRatings] = 200
    sub[Base.FocalLength] = IFDRational(35, 1)
    gps = exif.get_ifd(IFD.GPSInfo)
    gps[GPS.GPSVersionID] = b"\x02\x02\x00\x00"
    gps[GPS.GPSLatitudeRef] = "N"
    gps[GPS.GPSLatitude] = dms(35.9045)
    gps[GPS.GPSLongitudeRef] = "W"
    gps[GPS.GPSLongitude] = dms(79.0469)
    gps[GPS.GPSAltitudeRef] = 0
    gps[GPS.GPSAltitude] = IFDRational(123, 1)
    gradient(64, 48).save(HERE / "photo.jpg", quality=80, exif=exif)


def ffmpeg(*args):
    subprocess.run(
        ["ffmpeg", "-loglevel", "error", "-y", *args[:-1], "-fflags", "+bitexact", args[-1]],
        check=True,
    )


TAGS = {
    "title": "A440",
    "artist": "lyst samples",
    "album": "Test Tones",
    "date": "2024",
    "track": "1/2",
    "genre": "Test",
}


def tags():
    return [arg for k, v in TAGS.items() for arg in ("-metadata", f"{k}={v}")]


def audio():
    tone = ["-f", "lavfi", "-i", "sine=frequency=440:duration=1:sample_rate=8000"]
    with tempfile.TemporaryDirectory() as tmp:
        cover = Path(tmp) / "cover.png"
        gradient(16, 16).save(cover)
        ffmpeg(
            *tone,
            "-i", str(cover),
            "-map", "0", "-map", "1",
            "-c:a", "libmp3lame", "-b:a", "32k", "-ac", "1",
            "-c:v", "copy", "-disposition:v", "attached_pic",
            "-metadata:s:v", "comment=Cover (front)",
            "-id3v2_version", "3",
            "-flags:a", "+bitexact",
            *tags(),
            str(HERE / "tone.mp3"),
        )
    ffmpeg(
        *tone,
        "-c:a", "flac", "-ac", "1",
        "-flags:a", "+bitexact",
        *tags(),
        "-metadata", "track=2/2",
        str(HERE / "tone.flac"),
    )


def video():
    ffmpeg(
        "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=1:sample_rate=8000",
        "-c:v", "libx264", "-preset", "veryslow", "-crf", "35", "-pix_fmt", "yuv420p",
        "-c:a", "aac", "-b:a", "16k", "-ac", "1",
        "-flags:v", "+bitexact", "-flags:a", "+bitexact",
        "-metadata", "title=lyst sample clip",
        "-metadata", "creation_time=2024-03-04T10:22:31Z",
        # Written where Android phones keep it, moov/udta/©xyz.
        "-metadata", "location=+35.9045-079.0469+123/",
        "-movflags", "+faststart",
        str(HERE / "clip.mov"),
    )


photo()
audio()
video()

#!/usr/bin/env bash
# Generate a small synthetic media set for development (needs ffmpeg + exiftool).
# Usage: scripts/make-samples.sh [out_dir]   (default: ./samples)
set -euo pipefail
OUT="${1:-samples}"
rm -rf "$OUT" && mkdir -p "$OUT"/{E/phone/2019,F/backup/phone/2019,E/insta,E/wechat,E/raw,E/odd}
cd "$OUT"
ff() { ffmpeg -loglevel error -y "$@"; }
et() { exiftool -q -overwrite_original "$@"; }

# iPhone-style Live Photo: JPG + 2.5 s MOV sharing a ContentIdentifier, GPS, +08:00 offset, portrait orientation
ff -f lavfi -i testsrc2=size=1600x1200 -frames:v 1 E/phone/2019/IMG_0001.JPG
et -DateTimeOriginal="2019:03:04 10:20:30" -OffsetTimeOriginal="+08:00" -Make=Apple -Model="iPhone XS" \
   -GPSLatitude=31.2304 -GPSLatitudeRef=N -GPSLongitude=121.4737 -GPSLongitudeRef=E -ContentIdentifier=ABC \
   -Orientation#=6 E/phone/2019/IMG_0001.JPG
ff -f lavfi -i testsrc=size=640x480:rate=30 -t 2.5 -c:v libx264 -pix_fmt yuv420p E/phone/2019/IMG_0001.MOV
et -Keys:ContentIdentifier=ABC -Keys:CreationDate="2019:03:04 10:20:30+08:00" E/phone/2019/IMG_0001.MOV
# exact duplicate on another "drive"
cp -p E/phone/2019/IMG_0001.JPG F/backup/phone/2019/IMG_0001.JPG
# ordinary video, date only in the file name
ff -f lavfi -i testsrc=size=1280x720:rate=30 -t 8 -c:v libx264 -pix_fmt yuv420p E/phone/2019/VID_20190405_101010.mp4
# no EXIF: dates from WeChat / screenshot file names
ff -f lavfi -i color=c=red:size=800x600 -frames:v 1 E/wechat/mmexport1546300800000.jpg
ff -f lavfi -i color=c=blue:size=1080x2340 -frames:v 1 "E/wechat/Screenshot_2020-05-01-10-20-30-123_com.tencent.mm.png"
ff -f lavfi -i color=c=green:size=600x600 -frames:v 1 "E/wechat/微信图片_20210102030405.jpg"
# camera JPG
ff -f lavfi -i testsrc2=size=1200x800 -frames:v 1 E/raw/DSC_0002.JPG
et -DateTimeOriginal="2018:07:01 08:00:00" -Make=NIKON -Model="D750" E/raw/DSC_0002.JPG
# Insta360-style names: INSP photo, INSV video + LRV proxy
ff -f lavfi -i testsrc2=size=2880x1440 -frames:v 1 -f mjpeg E/insta/IMG_20230101_130000_00_002.insp
ff -f lavfi -i testsrc=size=1920x960:rate=30 -t 3 -c:v libx264 -pix_fmt yuv420p -f mp4 E/insta/VID_20230101_120000_00_001.insv
ff -f lavfi -i testsrc=size=736x368:rate=30 -t 3 -c:v libx264 -pix_fmt yuv420p -f mp4 E/insta/LRV_20230101_120000_01_001.lrv
# edge cases: empty, PNG named .jpg, truncated JPEG, Google Takeout sidecar
: > E/odd/empty.jpg
ff -f lavfi -i color=c=yellow:size=300x300 -frames:v 1 -f image2 -c:v png E/odd/actually_png.jpg
head -c 5000 E/phone/2019/IMG_0001.JPG > E/odd/truncated.jpg
echo '{"photoTakenTime":{"timestamp":"1500000000"},"geoData":{"latitude":35.68,"longitude":139.76}}' > E/odd/takeout.jpg.json
ff -f lavfi -i color=c=purple:size=400x300 -frames:v 1 E/odd/takeout.jpg
touch -d "2016-01-01" E/odd/takeout.jpg
echo "samples written to $(pwd)"

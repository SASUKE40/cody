package main

// Images that go with a message. Providers reject large images, so a
// picture is made no larger than they take before it is sent.

import (
	"bytes"
	"encoding/base64"
	"errors"
	"image"
	"image/color"
	"image/jpeg"
	"image/png"
	"net/http"
	"slices"

	"golang.org/x/image/draw"
	_ "golang.org/x/image/webp"

	_ "image/gif"

	"github.com/egoist/mygo/ui"
)

const (
	// The longest side and the most bytes of an image a provider reads.
	sendSide  = 1568
	sendBytes = 3 << 20
	// The longest side of the copy the window shows.
	showSide = 480
)

var kinds = []string{"image/png", "image/jpeg", "image/gif", "image/webp"}

var errPicture = errors.New("Attach PNG, JPEG, GIF or WebP images.")

// A picture is an image ready to send, with a small copy to show.
type picture struct {
	// data is the image in base64, as the engine takes it.
	data string
	show *ui.Bitmap
}

func scaled(img image.Image, side int) image.Image {
	box := img.Bounds()
	longest := max(box.Dx(), box.Dy())
	if longest <= side {
		return img
	}
	out := image.NewRGBA(image.Rect(0, 0, max(box.Dx()*side/longest, 1), max(box.Dy()*side/longest, 1)))
	draw.CatmullRom.Scale(out, out.Bounds(), img, box, draw.Src, nil)
	return out
}

// shrink gives an image as a provider takes it: at most sendSide on its
// longest side and sendBytes long. One that fits already stays as it is.
func shrink(data []byte) ([]byte, image.Image, error) {
	kind := http.DetectContentType(data)
	img, _, err := image.Decode(bytes.NewReader(data))
	if err != nil {
		return nil, nil, errPicture
	}
	box := img.Bounds()
	if box.Dx() == 0 || box.Dy() == 0 {
		return nil, nil, errPicture
	}
	if max(box.Dx(), box.Dy()) <= sendSide && len(data) <= sendBytes {
		return data, img, nil
	}
	img = scaled(img, sendSide)
	var out bytes.Buffer
	if kind != "image/jpeg" {
		if err = png.Encode(&out, img); err == nil && out.Len() <= sendBytes {
			return out.Bytes(), img, nil
		}
		out.Reset()
	}
	// JPEG has no transparency: the picture goes on white.
	flat := image.NewRGBA(img.Bounds())
	draw.Draw(flat, flat.Bounds(), image.NewUniform(color.White), image.Point{}, draw.Src)
	draw.Draw(flat, flat.Bounds(), img, img.Bounds().Min, draw.Over)
	if err = jpeg.Encode(&out, flat, &jpeg.Options{Quality: 90}); err != nil {
		return nil, nil, err
	}
	return out.Bytes(), flat, nil
}

// newPicture makes a picture of an image file's bytes.
func newPicture(data []byte) (*picture, error) {
	sent, img, err := shrink(data)
	if err != nil {
		return nil, err
	}
	return &picture{base64.StdEncoding.EncodeToString(sent), ui.NewBitmap(scaled(img, showSide))}, nil
}

// A checkpoint is untrusted: its image is only decoded as one of the image types.
func oldPicture(kind, data string) *ui.Bitmap {
	raw, err := base64.StdEncoding.DecodeString(data)
	if err != nil || !slices.Contains(kinds, kind) {
		return nil
	}
	img, _, err := image.Decode(bytes.NewReader(raw))
	if err != nil || img.Bounds().Empty() {
		return nil
	}
	return ui.NewBitmap(scaled(img, showSide))
}

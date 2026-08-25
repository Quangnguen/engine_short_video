# mintube-renderer

Expo module bridging into `crates/renderer-ffi` — an on-device Rust (tiny-skia) video renderer.
Renders a Composition (background image + word-timed karaoke captions, more coming) straight
into a `SurfaceView`'s native buffer via JNI, with a `Choreographer`-driven draw loop (no JS in
the per-frame path).

**Android only for now.** `ios/MintubeRenderer.podspec` is still the default stub
`create-expo-module` scaffolds — there is no Rust binary built for iOS yet, don't try to build it
on that platform. Prebuilt `.so` files ship inside this package for `arm64-v8a` and `x86_64`
(the two Android ABIs used during development — a real ARM device and the x86_64 emulator), so
consuming apps never compile Rust themselves.

This is a **native module**: it will not run inside Expo Go. Consumers need a development build
(`expo prebuild` + `expo run:android`, or an EAS dev-client build).

## Install

This package isn't published to any registry — it ships as a local tarball
(`mintube-renderer-<version>.tgz`, built via `npm pack` from this directory). Get the tarball
(clone this repo, or receive the file directly), then in the consuming Expo project:

```bash
npm install /path/to/mintube-renderer-0.1.0.tgz
```

or add it to `package.json` directly and run `npm install`:

```json
"dependencies": {
  "mintube-renderer": "file:../mintube-renderer-0.1.0.tgz"
}
```

## Build a new tarball

After changing anything under `src/` or `android/`, rebuild and re-pack from this directory:

```bash
npm run build
npm pack --pack-destination ..
```

If `crates/renderer-ffi` itself changed, rebuild the `.so` files first and copy them into
`android/src/main/jniLibs/{arm64-v8a,x86_64}/` before packing — see the root repo's renderer
architecture notes for the NDK cross-compile commands.

## Set up in a consuming app

```bash
npx expo prebuild --platform android
npx expo run:android
```

Autolinking picks the module up automatically (declared in `expo-module.config.json`) — no
`app.json` plugin config needed.

## Usage

```tsx
import { MintubeRendererView, MintubeRendererSource } from 'mintube-renderer';

const source: MintubeRendererSource = {
  compositionJson, // ir::comp::CompNode JSON (e.g. a CompGroup with an Image leaf + a Captions node)
  fontBase64,       // a TTF/OTF font, base64-encoded
  width: 1080,
  height: 1920,
  bg: '#1B1206',
  imageUri: 'card',       // matches the `uri` referenced by an Image leaf in compositionJson
  imageBase64,             // the image bytes (PNG/JPEG) for that uri, base64-encoded
};

<MintubeRendererView source={JSON.stringify(source)} style={{ width: 1080, height: 1920 }} />
```

There's also a lower-level `sceneJson` prop for a pre-baked, render-ready `ir::scene::Scene` JSON
(no text lowering) — see `MintubeRendererViewProps` in `src/MintubeRendererView.tsx`.

`expo-app/App.tsx` in this repo is a full working example: it loads a real card image + a 47-word
`subtitles.srt` transcript, builds the Composition JSON, and renders it.

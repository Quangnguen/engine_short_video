import { requireNativeView } from 'expo';
import * as React from 'react';
import { ViewProps } from 'react-native';

/** JSON-string body of the `source` prop — kept as a single string prop (not several) so
 * there's no ordering hazard between which field the native side sees applied first. */
export type MintubeRendererSource = {
  /** An ir::comp::CompNode (TextBlock/Captions/Group), lowered on-device with `fontBase64`. */
  compositionJson: string;
  /** A TTF/OTF font, base64-encoded — used as the "default" face for any text/captions. */
  fontBase64: string;
  /** Render-target resolution in pixels (e.g. 1080x1920) — independent of the view's on-screen
   * dp size; Android scales the surface buffer to fit. */
  width: number;
  height: number;
  bg?: string;
  /** Registers under this uri for any `{"type":"image","uri":...}` leaf in the composition. */
  imageUri?: string;
  imageBase64?: string;
};

export type MintubeRendererViewProps = ViewProps & {
  /** A render-ready ir::scene::Scene, JSON-encoded (no text lowering — for pre-baked scenes). */
  sceneJson?: string;
  /** A Composition (+ font, + optional image) to lower and render on-device. See
   * `MintubeRendererSource` — pass `JSON.stringify(source)` here. */
  source?: string;
};

const NativeView: React.ComponentType<MintubeRendererViewProps> =
  requireNativeView('MintubeRenderer');

export default function MintubeRendererView(props: MintubeRendererViewProps) {
  return <NativeView {...props} />;
}

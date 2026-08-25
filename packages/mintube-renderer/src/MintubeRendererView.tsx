import { requireNativeView } from 'expo';
import * as React from 'react';
import { ViewProps } from 'react-native';

export type MintubeRendererViewProps = ViewProps & {
  /** A render-ready ir::scene::Scene, JSON-encoded (not a Composition — no text lowering happens on-device). */
  sceneJson: string;
};

const NativeView: React.ComponentType<MintubeRendererViewProps> =
  requireNativeView('MintubeRenderer');

export default function MintubeRendererView(props: MintubeRendererViewProps) {
  return <NativeView {...props} />;
}

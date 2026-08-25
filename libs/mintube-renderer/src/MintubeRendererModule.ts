import { NativeModule, requireNativeModule } from 'expo';

declare class MintubeRendererModule extends NativeModule<{}> {
  createScene(json: string): number;
  destroyScene(sceneId: number): void;
  renderFrameBytes(sceneId: number, timeMs: number, w: number, h: number): Uint8Array;
}

export default requireNativeModule<MintubeRendererModule>('MintubeRenderer');

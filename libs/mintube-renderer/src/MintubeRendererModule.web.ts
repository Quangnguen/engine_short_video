import { registerWebModule, NativeModule } from 'expo';

class MintubeRendererModule extends NativeModule<{}> {}

export default registerWebModule(MintubeRendererModule, 'MintubeRendererModule');

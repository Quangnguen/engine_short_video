import { StatusBar } from 'expo-status-bar';
import { StyleSheet, Text, View } from 'react-native';
import { MintubeRendererView } from 'mintube-renderer';

// A visible scene: dark background, a solid yellow rect — so the native view's onDraw loop
// (renderer_frame -> Bitmap.setPixels -> canvas.drawBitmap) has something to actually show,
// not just a solid color that could be a black-screen bug in disguise.
const SCENE = JSON.stringify({
  fps: 30,
  width: 200,
  height: 200,
  bg: '#1A1A1A',
  root: {
    type: 'group',
    children: [
      {
        type: 'rect',
        x: 40,
        y: 40,
        w: 120,
        h: 120,
        fill: { paint: 'solid', color: '#FFD23F' },
      },
    ],
  },
});

export default function App() {
  return (
    <View style={styles.container}>
      <Text style={styles.label}>MintubeRendererView — native draw loop</Text>
      <MintubeRendererView sceneJson={SCENE} style={styles.renderer} />
      <StatusBar style="auto" />
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
    backgroundColor: '#fff',
    alignItems: 'center',
    justifyContent: 'center',
    padding: 20,
  },
  label: {
    marginBottom: 12,
    fontSize: 13,
    color: '#333',
  },
  renderer: {
    width: 200,
    height: 200,
    backgroundColor: '#000',
  },
});

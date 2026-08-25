import { StatusBar } from 'expo-status-bar';
import { useEffect, useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';
import MintubeRenderer from 'mintube-renderer';

// bg #1AD67D -> RGBA(26,214,125,255): if the JNI round trip (create -> render -> destroy) is
// correct, that's exactly what the first pixel should read back as.
const SCENE = JSON.stringify({
  fps: 30,
  width: 4,
  height: 4,
  bg: '#1AD67D',
  root: { type: 'group' },
});

export default function App() {
  const [status, setStatus] = useState('running…');

  useEffect(() => {
    try {
      const sceneId = MintubeRenderer.createScene(SCENE);
      const pixels = MintubeRenderer.renderFrameBytes(sceneId, 0, 4, 4);
      MintubeRenderer.destroyScene(sceneId);
      const firstPixel = Array.from(pixels.slice(0, 4));
      setStatus(`sceneId=${sceneId} bytes=${pixels.length} firstPixel=[${firstPixel.join(',')}]`);
    } catch (e: any) {
      setStatus('ERROR: ' + (e?.message ?? String(e)));
    }
  }, []);

  return (
    <View style={styles.container}>
      <Text>renderer-ffi JNI smoke test</Text>
      <Text style={styles.mono}>{status}</Text>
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
  mono: {
    marginTop: 12,
    fontFamily: 'monospace',
    textAlign: 'center',
  },
});

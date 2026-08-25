import { Asset } from 'expo-asset';
import { File } from 'expo-file-system';
import { StatusBar } from 'expo-status-bar';
import { useEffect, useState } from 'react';
import { ActivityIndicator, StyleSheet, Text, View } from 'react-native';
import { MintubeRendererView, MintubeRendererSource } from 'mintube-renderer';

// Real content from the "Lành" channel factory output (0012-gui-nguoi-yeu-tuong-lai): a card
// image + word-timed captions. motion_plan.json's per-body-part orbital animation has no engine
// equivalent yet (no cutout-layer images either), so it's intentionally not wired up here.
const WORDS = [
  { text: 'Gửi', start: 0, end: 0.38 },
  { text: 'người', start: 0.38, end: 0.58 },
  { text: 'yêu', start: 0.58, end: 0.9 },
  { text: 'tương', start: 0.9, end: 1.12 },
  { text: 'lai', start: 1.12, end: 1.46 },
  { text: 'của', start: 1.46, end: 1.58 },
  { text: 'tớ', start: 1.58, end: 1.92 },
  { text: 'Nếu', start: 2.46, end: 2.78 },
  { text: 'sau', start: 2.78, end: 2.94 },
  { text: 'này', start: 2.94, end: 3.24 },
  { text: 'có', start: 3.24, end: 3.46 },
  { text: 'duyên', start: 3.46, end: 3.76 },
  { text: 'ở', start: 3.76, end: 3.9 },
  { text: 'cạnh', start: 3.9, end: 4.06 },
  { text: 'nhau', start: 4.06, end: 4.44 },
  { text: 'lỡ', start: 4.9, end: 5.06 },
  { text: 'tớ', start: 5.06, end: 5.24 },
  { text: 'làm', start: 5.24, end: 5.46 },
  { text: 'sai', start: 5.46, end: 5.8 },
  { text: 'hãy', start: 6.32, end: 6.46 },
  { text: 'dịu', start: 6.46, end: 6.72 },
  { text: 'dàng', start: 6.72, end: 6.98 },
  { text: 'nói', start: 6.98, end: 7.24 },
  { text: 'cho', start: 7.24, end: 7.44 },
  { text: 'tớ', start: 7.44, end: 7.7 },
  { text: 'biết', start: 7.7, end: 7.86 },
  { text: 'đừng', start: 8.42, end: 8.56 },
  { text: 'vội', start: 8.56, end: 8.8 },
  { text: 'rời', start: 8.8, end: 9 },
  { text: 'xa', start: 9, end: 9.42 },
  { text: 'vì', start: 9.42, end: 9.8 },
  { text: 'những', start: 9.8, end: 9.98 },
  { text: 'hiểu', start: 9.98, end: 10.28 },
  { text: 'lầm', start: 10.28, end: 10.6 },
  { text: 'Và', start: 10.6, end: 11.16 },
  { text: 'nhớ', start: 11.16, end: 11.46 },
  { text: 'ôm', start: 11.46, end: 11.74 },
  { text: 'tớ', start: 11.74, end: 11.94 },
  { text: 'thật', start: 11.94, end: 12.12 },
  { text: 'nhiều', start: 12.12, end: 12.38 },
  { text: 'nhé', start: 12.38, end: 12.88 },
  { text: 'vì', start: 13.14, end: 13.26 },
  { text: 'tớ', start: 13.26, end: 13.66 },
  { text: 'thích', start: 14, end: 14.26 },
  { text: 'được', start: 14.26, end: 14.44 },
  { text: 'ôm', start: 14.44, end: 14.78 },
  { text: 'lắm', start: 14.78, end: 17.16 },
];

const RENDER_W = 1080;
const RENDER_H = 1920;

// A CompGroup: the card image behind, karaoke captions on top — lowered on-device by
// renderer_scene_create_from_composition (words -> per-word glyph Paths via crates/lower).
const COMPOSITION = JSON.stringify({
  children: [
    { type: 'image', x: 0, y: 0, w: RENDER_W, h: RENDER_H, uri: 'card', fit: 'cover' },
    { words: WORDS },
  ],
});

export default function App() {
  const [source, setSource] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      try {
        const [cardAsset, fontAsset] = await Asset.loadAsync([
          require('./assets/lanh-card.jpg'),
          require('./assets/BeVietnamPro-Regular.ttf'),
        ]);
        const [imageBase64, fontBase64] = await Promise.all([
          new File(cardAsset.localUri ?? cardAsset.uri).base64(),
          new File(fontAsset.localUri ?? fontAsset.uri).base64(),
        ]);
        if (cancelled) return;
        const src: MintubeRendererSource = {
          compositionJson: COMPOSITION,
          fontBase64,
          width: RENDER_W,
          height: RENDER_H,
          bg: '#1B1206',
          imageUri: 'card',
          imageBase64,
        };
        setSource(JSON.stringify(src));
      } catch (e) {
        if (!cancelled) setError(String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <View style={styles.container}>
      <Text style={styles.label}>Gửi người yêu tương lai — on-device preview</Text>
      {error ? (
        <Text style={styles.error}>{error}</Text>
      ) : source ? (
        <MintubeRendererView source={source} style={styles.renderer} />
      ) : (
        <ActivityIndicator />
      )}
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
    textAlign: 'center',
  },
  error: {
    color: '#B00020',
    fontSize: 12,
  },
  renderer: {
    width: RENDER_W / 6,
    height: RENDER_H / 6,
    backgroundColor: '#000',
  },
});

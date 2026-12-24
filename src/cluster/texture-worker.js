import { shadeSphere } from './material';

self.onmessage = ({ data: jobs }) => {
  const batch = jobs.map(({ n, color, tint }) => {
    const image = new ImageData(180, 180);
    shadeSphere(image, n, color, tint);
    return { n, image };
  });
  self.postMessage(batch, batch.map(({ image }) => image.data.buffer));
};

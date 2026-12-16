// WGS-84 -> GCJ-02, the shifted coordinates that maps made in mainland China are drawn in.
// Same formula as the server (map.rs); used for the camera and a focused position.
const A = 6378245.0;
const EE = 0.006693421622965943;

const outOfChina = (lat: number, lon: number) => lon < 72.004 || lon > 137.8347 || lat < 0.8293 || lat > 55.8271;

export function wgsToGcj(lat: number, lon: number): [number, number] {
  if (outOfChina(lat, lon)) return [lat, lon];
  const { PI, sin, cos, sqrt, abs } = Math;
  const x = lon - 105;
  const y = lat - 35;
  let dLat = -100 + 2 * x + 3 * y + 0.2 * y * y + 0.1 * x * y + 0.2 * sqrt(abs(x));
  dLat += ((20 * sin(6 * x * PI) + 20 * sin(2 * x * PI)) * 2) / 3;
  dLat += ((20 * sin(y * PI) + 40 * sin((y / 3) * PI)) * 2) / 3;
  dLat += ((160 * sin((y / 12) * PI) + 320 * sin((y * PI) / 30)) * 2) / 3;
  let dLon = 300 + x + 2 * y + 0.1 * x * x + 0.1 * x * y + 0.1 * sqrt(abs(x));
  dLon += ((20 * sin(6 * x * PI) + 20 * sin(2 * x * PI)) * 2) / 3;
  dLon += ((20 * sin(x * PI) + 40 * sin((x / 3) * PI)) * 2) / 3;
  dLon += ((150 * sin((x / 12) * PI) + 300 * sin((x / 30) * PI)) * 2) / 3;
  const radLat = (lat / 180) * PI;
  const magic = 1 - EE * sin(radLat) ** 2;
  const sqrtMagic = sqrt(magic);
  dLat = (dLat * 180) / (((A * (1 - EE)) / (magic * sqrtMagic)) * PI);
  dLon = (dLon * 180) / ((A / sqrtMagic) * cos(radLat) * PI);
  return [lat + dLat, lon + dLon];
}

/** Keep the camera on the same ground position when leaving a GCJ-02 source. */
export function gcjToWgs(lat: number, lon: number): [number, number] {
  let y = lat;
  let x = lon;
  for (let i = 0; i < 5; i++) {
    const [projectedLat, projectedLon] = wgsToGcj(y, x);
    y += lat - projectedLat;
    x += lon - projectedLon;
  }
  return [y, x];
}

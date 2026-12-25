import qrcode from "qrcode-generator";
import { pairingText, type Lan } from "./pairing";

/** The code a phone scans to pair, as an image URL. */
export function pairingQR(origin: string, code: string, lan?: Lan | null) {
  const qr = qrcode(0, "M");
  qr.addData(pairingText(origin, code, lan));
  qr.make();
  return qr.createDataURL(5);
}

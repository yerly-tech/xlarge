/** Yerly XL on a phone whose plain storage does not take who was answered. */

import { Storage, mount } from "nsh";
import { PhoneApp } from "../client/PhoneApp";
import settings from "../xl/settings.json";

const setItem = Storage.setItem.bind(Storage);
Storage.setItem = (name, value) =>
  name.startsWith("answered ") ? Promise.reject(new Error("no space left")) : setItem(name, value);

mount(() => <PhoneApp settings={settings} />);

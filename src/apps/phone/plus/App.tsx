import { mount } from "nsh";
import { PhoneApp } from "../client/PhoneApp";
import settings from "./settings.json";

mount(() => <PhoneApp settings={settings} />);

/**
 * The catalog's `Image`, with its pictures brought by the app's own door. The
 * renderer's own hands an address to the phone, which asks whoever is there.
 */

import { Image, Text, View, computed, signal, type ImageStyle, type JSX } from "nsh";
import { unwrapBinding, unwrapOptionalString, type A2uiComponentProps } from "a2ui-nsh";

const SIZE: ImageStyle = {
  width: "100%",
  maxWidth: 480,
  height: 240,
  borderRadius: 8,
  objectFit: "contain",
};

/** The sources a value names: one, or a list of them. */
const sourcesOf = (value: unknown): readonly string[] =>
  (Array.isArray(value) ? value : [value]).filter(
    (source): source is string => typeof source === "string" && source.trim() !== "",
  );

export interface PictureParts {
  readonly translate: (code: string) => string;
  /** The picture as a `data:` URL, or `null` where there is none to draw. */
  readonly picture: (source: string) => Promise<string | null>;
  /** Said of a picture that is not drawn and has no words of its own. */
  readonly noPicture: string;
}

function One(props: {
  source: string | undefined;
  testID: string;
  label: string | undefined;
  parts: PictureParts;
}): JSX.Element {
  /** `undefined` while it is on its way, `null` when there is none. */
  const drawn = signal<string | null | undefined>(props.source === undefined ? null : undefined);
  if (props.source !== undefined) void props.parts.picture(props.source.trim()).then(drawn.set);
  const words = (): string => props.label ?? props.parts.noPicture;
  return (
    <If
      when={typeof drawn() === "string"}
      else={
        <View
          testID={props.testID}
          role="image"
          accessibilityLabel={words()}
          class="items-center justify-center border border-border bg-muted p-3"
          style={SIZE}
        >
          <If when={drawn() === null}>
            <Text class="text-center text-muted-foreground">{words()}</Text>
          </If>
        </View>
      }
    >
      <Image
        testID={props.testID}
        src={drawn() ?? undefined}
        role="image"
        accessibilityLabel={props.label}
        style={SIZE}
        onError={() => drawn.set(null)}
      />
    </If>
  );
}

export function Picture(props: { part: A2uiComponentProps; parts: PictureParts }): JSX.Element {
  const { part, parts } = props;
  const sources = computed(() => sourcesOf(unwrapBinding(part.bridge.prop("src")())));
  const label = computed(() => {
    const code = unwrapOptionalString(part.bridge.prop("label")());
    return code === undefined ? undefined : parts.translate(code);
  });
  const each = computed(() => (sources().length === 0 ? [undefined] : sources()));
  return (
    <View class="flex-row flex-wrap gap-3">
      <Each of={each().map((source, index) => ({ source, index }))} key={(one) => `${one.index}:${one.source ?? ""}`}>
        {(one) => (
          <One
            source={one().source}
            testID={each().length === 1 ? part.testId : `${part.testId}:${one().index}`}
            label={label()}
            parts={parts}
          />
        )}
      </Each>
    </View>
  );
}

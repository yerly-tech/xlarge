/** The few parts the app draws itself, on the theme's tokens. */

import { Text, View, type JSX } from "nsh";
import { Button, Input } from "nsh/base";
import type { Notice } from "./shell";
import { say } from "./words";

export function Action(props: {
  label: string;
  hint?: string;
  testID: string;
  quiet?: boolean;
  disabled?: boolean;
  onPress: () => void;
}): JSX.Element {
  return (
    <Button
      testID={props.testID}
      accessibilityLabel={props.label}
      accessibilityHint={props.hint}
      disabled={props.disabled === true}
      onPress={props.onPress}
      class={
        props.quiet === true
          ? "min-h-[44px] justify-center rounded-(--radius) border border-border bg-card px-4 py-2 active:bg-accent disabled:opacity-50"
          : "min-h-[44px] justify-center rounded-(--radius) bg-primary px-4 py-2 active:opacity-80 disabled:opacity-50"
      }
    >
      <Text
        class={
          props.quiet === true
            ? "text-base font-medium text-foreground"
            : "text-base font-medium text-primary-foreground"
        }
      >
        {props.label}
      </Text>
      <If when={props.hint}>
        {(hint) => (
          <Text
            class={
              props.quiet === true
                ? "text-sm text-muted-foreground"
                : "text-sm text-primary-foreground"
            }
          >
            {hint()}
          </Text>
        )}
      </If>
    </Button>
  );
}

/**
 * A button in the system's bar at the top. The bar is 44 points high at every
 * text size and, on iOS, draws a button's shape itself, so this one has none of
 * its own and grows only as far as the bar's own title does.
 */
export function BarAction(props: {
  label: string;
  testID: string;
  onPress: () => void;
}): JSX.Element {
  return (
    <Button
      testID={props.testID}
      accessibilityLabel={props.label}
      onPress={props.onPress}
      class="h-[44px] justify-center px-2 active:opacity-60"
    >
      <Text maxFontSizeMultiplier={1.2} class="truncate text-base font-medium text-foreground">
        {props.label}
      </Text>
    </Button>
  );
}

export function Box(props: {
  label: string;
  example: string;
  testID: string;
  value: string;
  url?: boolean;
  onChange: (value: string) => void;
  onSubmit?: () => void;
}): JSX.Element {
  return (
    <View class="gap-1">
      <Text class="text-sm font-medium text-foreground">{props.label}</Text>
      <Input
        testID={props.testID}
        accessibilityLabel={props.label}
        value={props.value}
        placeholder={props.example}
        keyboardType={props.url === true ? "url" : "default"}
        autoCapitalize="none"
        autoCorrect={false}
        class="min-h-[44px] rounded-(--radius) border border-input bg-card px-3 py-2 text-base text-foreground focus:border-ring"
        onChange={(event) => props.onChange(event.value)}
        onSubmit={() => props.onSubmit?.()}
      />
    </View>
  );
}

/**
 * Which server a page is of: the app's own frame, over everything the server
 * draws. Its colour runs from edge to edge, and what a server draws lies in the
 * page's margins under it, so no screen can show another server's name in it.
 * The name is never cut short: its end is what says whose it is.
 */
export function ServerBar(props: { host: string }): JSX.Element {
  return (
    <View
      testID="server"
      role="text"
      accessible
      accessibilityLabel={`${say("bar.server")} ${props.host}`}
      class="w-full flex-row flex-wrap gap-x-2 bg-primary px-4 py-2"
    >
      <Text class="text-sm text-primary-foreground">{say("bar.server")}</Text>
      <Text testID="server-host" class="shrink text-sm font-semibold text-primary-foreground">
        {props.host}
      </Text>
    </View>
  );
}

/** What went wrong or was done, over what stays drawn. Read out as it comes. */
export function NoticeBar(props: { notice: Notice | null; onDismiss: () => void }): JSX.Element {
  return (
    <If when={props.notice}>
      {(notice) => (
        <View
          testID="notice"
          role="alert"
          accessibilityLiveRegion="assertive"
          class="gap-2 border-b border-border bg-popover px-4 py-3"
        >
          <Text testID="notice-text" class="text-sm text-popover-foreground">
            {notice().text}
          </Text>
          <View class="flex-row flex-wrap gap-2">
            <If when={notice().retry}>
              {(retry) => (
                <Action testID="retry" label={say("action.retry")} onPress={() => retry()()} />
              )}
            </If>
            <Action testID="dismiss" quiet label={say("action.dismiss")} onPress={props.onDismiss} />
          </View>
        </View>
      )}
    </If>
  );
}

/**
 * The catalog's `Table` on a narrow screen, where its rows open a record: one
 * line for the main column and one for its `below`, each as tall as its text
 * needs. The renderer's own table keeps every value on one line, however long,
 * and a company's name alone is longer than a phone is wide. What it sends is
 * what the renderer's sends; a table that does more than this is left to it.
 */

import { Text, View, signal, untracked, type JSX } from "nsh";
import { Input } from "nsh/base";
import { unwrapBinding, unwrapOptionalString, type A2uiComponentProps } from "a2ui-nsh";
import { isObject, type Json } from "./protocol";

/** What a table may say beyond a list of rows, and is not drawn here. */
const MORE_THAN_ROWS = ["group", "cards", "build", "when", "unless"];

const isText = (value: unknown): value is string | number =>
  typeof value === "string" || typeof value === "number";

const mainColumn = (props: A2uiComponentProps): Json => {
  const columns = props.bridge.prop("columns")();
  const first: unknown = Array.isArray(columns) ? columns[0] : undefined;
  return isObject(first) ? first : {};
};

const opens = (props: A2uiComponentProps): string | undefined =>
  unwrapOptionalString(props.bridge.prop("rowAction")());

/** Whether a table is no more than rows that open something. */
export function onlyRows(props: A2uiComponentProps): boolean {
  const columns = props.bridge.prop("columns")();
  const main = mainColumn(props);
  return (
    opens(props) !== undefined &&
    Array.isArray(columns) &&
    columns.length === 1 &&
    ["format", "enumPrefix", "tones", "toneField", "unitField"].every(
      (key) => main[key] === undefined,
    ) &&
    MORE_THAN_ROWS.every((name) => props.bridge.prop(name)() === undefined)
  );
}

export function RowList(props: {
  part: A2uiComponentProps;
  translate: (code: string) => string;
  searchLabel: string;
  emptyLabel: string;
  pending: (id: string) => boolean;
}): JSX.Element {
  const { part } = props;
  const read = (name: string): unknown => part.bridge.prop(name)();
  const query = signal(untracked(() => unwrapOptionalString(read("searchText"))) ?? "");
  const rows = (): readonly Json[] => {
    const value = unwrapBinding(read("rows"));
    return Array.isArray(value) ? value.filter(isObject) : [];
  };
  const text = (row: Json, field: unknown): string => {
    const value = typeof field === "string" ? row[field] : undefined;
    return isText(value) ? String(value) : "";
  };

  const send = (name: string, context: Json): void => {
    void part.store.resolver
      .dispatchNodeAction(part.node, { event: { name, context } }, { userActivation: true })
      // The shell says what went wrong; the renderer only hears "not sent".
      .catch(() => undefined);
  };
  const search = (typed: string): void => {
    const action = unwrapOptionalString(read("searchAction"));
    if (action === undefined) return;
    const input = read("searchInput");
    const words = typed.trim();
    send(action, { ...(isObject(input) ? input : {}), ...(words === "" ? {} : { query: words }) });
  };
  const open = (row: Json): void => {
    const action = opens(part);
    if (action !== undefined && row["id"] !== undefined) send(action, { id: row["id"] });
  };

  return (
    <View testID={`${part.testId}:container`} class="gap-2">
      <If when={unwrapOptionalString(read("title"))}>
        {(title) => (
          <Text role="header" class="text-base font-semibold text-foreground">
            {props.translate(title())}
          </Text>
        )}
      </If>
      <If when={read("search") === true && read("searchAction") !== undefined}>
        <Input
          testID={`${part.testId}:search`}
          value={query()}
          placeholder={props.searchLabel}
          accessibilityLabel={props.searchLabel}
          class="min-h-[44px] w-full rounded-(--radius) border border-input bg-background px-3 py-2 text-base text-foreground focus:border-ring"
          onChange={(event) => query.set(event.value)}
          onSubmit={(event) => search(event.text)}
        />
      </If>
      <If
        when={rows().length > 0}
        else={
          <If when={!props.pending(part.node.componentId)}>
            <Text testID={`${part.testId}:empty`} class="px-3 py-2 text-sm text-muted-foreground">
              {props.emptyLabel}
            </Text>
          </If>
        }
      >
        <View testID={part.testId} class="rounded-(--radius) border border-border bg-card">
          <Each of={rows()} key={(row) => String(row["id"])}>
            {(row) => (
              <View
                testID={`${part.testId}:row:id:${String(row()["id"])}`}
                role="button"
                accessibilityLabel={text(row(), mainColumn(part)["field"])}
                class="min-h-[44px] justify-center gap-1 border-b border-border px-3 py-2 active:bg-muted"
                onPress={() => open(row())}
              >
                <Text class="text-base text-foreground">{text(row(), mainColumn(part)["field"])}</Text>
                <If when={text(row(), mainColumn(part)["below"]) !== ""}>
                  <Text class="text-sm text-muted-foreground">
                    {text(row(), mainColumn(part)["below"])}
                  </Text>
                </If>
              </View>
            )}
          </Each>
        </View>
      </If>
    </View>
  );
}

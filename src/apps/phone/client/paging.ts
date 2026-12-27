/** When a list asks for its next page while somebody pulls it. */

export interface Pulled {
  readonly offset: { readonly y: number };
  readonly size: { readonly height: number };
  readonly contentSize: { readonly height: number };
}

/**
 * Answers, for one page, whether an event of a pull asks for more: two screens
 * before the end, so the rows are there in time, and once for each length of the
 * list. The events that follow an answer are still measured on the list as it
 * was before its rows were drawn, and would ask for a page nobody pulled to.
 */
export function pulling(): (event: Pulled) => boolean {
  let askedAt = -1;
  return ({ offset, size, contentSize }) => {
    if (offset.y <= 0 || offset.y + size.height * 3 < contentSize.height) return false;
    if (contentSize.height === askedAt) return false;
    askedAt = contentSize.height;
    return true;
  };
}

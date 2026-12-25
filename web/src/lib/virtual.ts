// Only the rows in view are drawn, for trees of thousands of tables and large results.
import { computed, onBeforeUnmount, onMounted, ref, type Ref } from "vue";

export function useVirtual(
  element: Ref<HTMLElement | null>,
  count: () => number,
  rowHeight: number,
  overscan = 8,
) {
  const top = ref(0);
  const height = ref(600);
  let observer: ResizeObserver | null = null;

  const measure = () => {
    const el = element.value;
    if (!el) return;
    top.value = el.scrollTop;
    height.value = el.clientHeight;
  };
  onMounted(() => {
    measure();
    observer = new ResizeObserver(measure);
    if (element.value) observer.observe(element.value);
  });
  onBeforeUnmount(() => observer?.disconnect());

  const first = computed(() =>
    Math.max(0, Math.min(Math.floor(top.value / rowHeight), count() - 1) - overscan),
  );
  const last = computed(() =>
    Math.min(count(), Math.ceil((top.value + height.value) / rowHeight) + overscan),
  );

  /** Scrolls so that the row is in view; `inset` is what a sticky header covers. */
  function reveal(index: number, inset = 0): void {
    const el = element.value;
    if (!el || index < 0) return;
    const start = index * rowHeight;
    if (start < el.scrollTop) el.scrollTop = start;
    else if (start + rowHeight + inset > el.scrollTop + el.clientHeight) {
      el.scrollTop = start + rowHeight + inset - el.clientHeight;
    }
    measure();
  }

  const page = computed(() => Math.max(1, Math.floor(height.value / rowHeight) - 1));

  return { first, last, page, measure, reveal };
}

<script setup lang="ts">
import { computed, nextTick, onMounted, ref } from 'vue';
import {
  cellTextOf,
  defaultO16Sort,
  displayKeyOf,
  hasVersionConflict,
  isServiceUnavailableError,
  isUnauthorizedError,
  MAX_RESIDENT_WINDOWS,
  type GridRow,
  type GridSavedEditor,
  type GridSortSpec,
  type GridWindowDto,
} from './gridModels';
import type { O16SimulatedServer } from './o16Dataset';
import { GridEditorStore, WindowedGridSource } from './windowedGridSource';

const props = defineProps<{
  server: O16SimulatedServer;
  editorStore: GridEditorStore;
  initialOrgId?: string;
  initialBookCode?: string;
  scopeKey?: string;
}>();

const activeOrgId = ref(props.initialOrgId ?? 'org-alpha');
const bookCode = ref(props.initialBookCode ?? 'MGMT');
const sortSpec = ref<GridSortSpec>(defaultO16Sort());
const currentWindowIndex = ref(0);
const activeWindow = ref<GridWindowDto | null>(null);
const statusText = ref('');
const errorBanner = ref('');
const errorStatus = ref<number | null>(null);
const trackedSnapshot = ref<GridSavedEditor | null>(null);
const editorInputRef = ref<HTMLInputElement | null>(null);
const residentCount = ref(0);
const discardedCount = ref(0);
const epochDisplay = ref(0);
const watermarkDisplay = ref<string | null>(null);

const source = new WindowedGridSource({
  call: (req) => props.server.fetch(req),
  editorStore: props.editorStore,
  orgId: activeOrgId.value,
  scopeKey: props.scopeKey ?? 'o16-list',
});

function syncCounters(): void {
  residentCount.value = source.residentWindows;
  discardedCount.value = source.discardedPrefetches;
  epochDisplay.value = source.currentEpoch;
  watermarkDisplay.value = source.currentWatermark;
  trackedSnapshot.value = source.savedEditor;
}

function buildFilters(): Record<string, unknown> {
  return {
    bookCode: bookCode.value,
    currency: 'RUB',
    period: { start: '2026-01-01', end: '2026-12-31' },
    accountId: 'acc_01J00000000000000000000016',
    orgId: activeOrgId.value, // stripped by wireGridFilters before wire send
  };
}

const conflictVisible = computed(() => hasVersionConflict(trackedSnapshot.value));
const rows = computed(() => activeWindow.value?.rows ?? []);

async function focusTrackedEditor(): Promise<void> {
  await nextTick();
  if (editorInputRef.value && trackedSnapshot.value && trackedSnapshot.value.reason === 'none') {
    editorInputRef.value.focus();
  }
}

async function loadWindow(targetIndex: number): Promise<void> {
  errorBanner.value = '';
  errorStatus.value = null;
  try {
    const win = await source.seekToWindow(targetIndex);
    if (win) {
      currentWindowIndex.value = targetIndex;
      activeWindow.value = win;
      statusText.value = `Окно ${targetIndex} загружено (${win.rows.length} строк).`;
    }
  } catch (err) {
    if (isUnauthorizedError(err)) {
      activeWindow.value = null;
      errorStatus.value = 403;
      errorBanner.value = '403: доступ к списку запрещён для текущей роли/организации.';
      statusText.value = '';
    } else if (isServiceUnavailableError(err)) {
      errorStatus.value = 503;
      errorBanner.value = '503: сервис временно недоступен. Повторите загрузку.';
    } else {
      errorBanner.value = err instanceof Error ? err.message : 'Ошибка загрузки окна.';
    }
  } finally {
    syncCounters();
  }
}

async function reloadFromStart(): Promise<void> {
  props.server.setSortView(sortSpec.value);
  source.reset(buildFilters(), { sort: sortSpec.value, clearWatermark: true });
  await loadWindow(0);
}

async function applyFilter(nextBookCode: string): Promise<void> {
  bookCode.value = nextBookCode;
  props.server.setSortView(sortSpec.value);
  source.reset(buildFilters(), { sort: sortSpec.value, clearWatermark: false });
  await loadWindow(0);
  const tracked = source.savedEditor;
  if (tracked) {
    const located = await source.locateRowByKey(tracked.rowId);
    if (located.found && located.windowIndex !== null) {
      currentWindowIndex.value = located.windowIndex;
      activeWindow.value = await source.page(located.windowIndex);
      statusText.value = located.message;
      syncCounters();
      await focusTrackedEditor();
    } else {
      statusText.value = located.message;
      syncCounters();
    }
  }
}

async function toggleSortDirection(): Promise<void> {
  sortSpec.value = {
    ...sortSpec.value,
    descending: !sortSpec.value.descending,
  };
  await reloadFromStart();
}

async function clearFilterAndRecover(): Promise<void> {
  bookCode.value = 'MGMT';
  props.server.setSortView(sortSpec.value);
  source.reset(buildFilters(), { sort: sortSpec.value, clearWatermark: false });
  const tracked = source.savedEditor;
  if (!tracked) {
    await loadWindow(0);
    return;
  }
  const located = await source.locateRowByKey(tracked.rowId);
  if (located.found && located.windowIndex !== null) {
    const win = await source.page(located.windowIndex);
    if (win) {
      currentWindowIndex.value = located.windowIndex;
      activeWindow.value = win;
    }
    errorBanner.value = '';
    errorStatus.value = null;
    statusText.value = located.message;
    syncCounters();
    await focusTrackedEditor();
  } else {
    if (located.reason === 'unauthorized') {
      activeWindow.value = null;
      errorStatus.value = 403;
      errorBanner.value = located.message;
    } else if (located.reason === 'unavailable') {
      errorStatus.value = 503;
      errorBanner.value = located.message;
    } else {
      errorBanner.value = '';
      errorStatus.value = null;
      statusText.value = located.message;
    }
    syncCounters();
  }
}

async function switchOrganization(nextOrgId: string): Promise<void> {
  activeOrgId.value = nextOrgId;
  props.server.activeOrgId = nextOrgId;
  source.switchOrg(nextOrgId);
  activeWindow.value = null;
  errorBanner.value = '';
  errorStatus.value = null;
  await reloadFromStart();
  if (source.savedEditor && source.savedEditor.reason === 'none') {
    await focusTrackedEditor();
  }
}

function beginEditRow(row: GridRow, initialDraft: string): void {
  source.startEdit({ row, column: 'value', draft: initialDraft, dirty: true });
  syncCounters();
}

function onDraftInput(event: Event): void {
  const input = event.target as HTMLInputElement;
  source.updateDraft(input.value);
  syncCounters();
}

onMounted(async () => {
  await reloadFromStart();
  if (source.savedEditor && source.savedEditor.reason === 'none') {
    await focusTrackedEditor();
  }
});

defineExpose({
  source,
  loadWindow,
  reloadFromStart,
  applyFilter,
  toggleSortDirection,
  clearFilterAndRecover,
  switchOrganization,
  beginEditRow,
  focusTrackedEditor,
  syncCounters,
});
</script>

<template>
  <section data-testid="o16-grid-workbench">
    <header data-testid="o16-header">
      <span data-testid="org-badge">{{ activeOrgId }}</span>
      <span data-testid="epoch-badge">epoch={{ epochDisplay }}</span>
      <span data-testid="watermark-badge">wm={{ watermarkDisplay ?? 'none' }}</span>
      <span data-testid="resident-badge">windows={{ residentCount }}/{{ MAX_RESIDENT_WINDOWS }}</span>
      <span data-testid="discarded-badge">discarded={{ discardedCount }}</span>
      <button type="button" data-testid="btn-filter-val2" @click="applyFilter('VAL2')">Фильтр = 2</button>
      <button type="button" data-testid="btn-filter-clear" @click="clearFilterAndRecover">Снять фильтр</button>
      <button type="button" data-testid="btn-sort-toggle" @click="toggleSortDirection">
        Сортировка: {{ sortSpec.descending ? 'DESC' : 'ASC' }}
      </button>
      <button type="button" data-testid="btn-seek-8001" @click="loadWindow(100)">К строке 08001</button>
      <button type="button" data-testid="btn-retry" @click="reloadFromStart">Повторить</button>
    </header>

    <div v-if="errorBanner" role="alert" data-testid="grid-error-banner" :data-status="errorStatus ?? ''">
      {{ errorBanner }}
    </div>

    <div v-if="statusText" data-testid="grid-status">{{ statusText }}</div>

    <div
      v-if="trackedSnapshot"
      data-testid="tracked-editor-panel"
      :data-row-key="trackedSnapshot.displayKey"
      :data-reason="trackedSnapshot.reason"
      :data-conflict="conflictVisible ? 'true' : 'false'"
    >
      <label :for="`editor-${trackedSnapshot.displayKey}`">
        Правка {{ trackedSnapshot.displayKey }} ({{ trackedSnapshot.reason }})
      </label>
      <input
        :id="`editor-${trackedSnapshot.displayKey}`"
        ref="editorInputRef"
        :data-testid="`editor-input-${trackedSnapshot.displayKey}`"
        :value="trackedSnapshot.draft"
        @input="onDraftInput"
      />
      <span data-testid="tracked-base-rev">base={{ trackedSnapshot.baseRevision ?? 'none' }}</span>
      <span v-if="conflictVisible" data-testid="tracked-comparison">
        Черновик: {{ trackedSnapshot.draft }} | Сервер ({{ trackedSnapshot.serverRevision }}):
        {{ trackedSnapshot.serverValue }}
      </span>
      <span v-if="trackedSnapshot.reason !== 'none'" data-testid="tracked-absence-message">
        {{ trackedSnapshot.message }}
      </span>
    </div>

    <table v-if="!errorStatus || errorStatus !== 403" data-testid="o16-table">
      <thead>
        <tr>
          <th>Код</th>
          <th>Значение</th>
          <th>Редакция</th>
          <th>Действие</th>
        </tr>
      </thead>
      <tbody>
        <tr
          v-for="row in rows"
          :key="row.key.ulid"
          :data-testid="`row-${displayKeyOf(row)}`"
          :data-revision="row.revision ?? ''"
        >
          <td>{{ displayKeyOf(row) }}</td>
          <td :data-testid="`val-${displayKeyOf(row)}`">{{ cellTextOf(row, 'value') }}</td>
          <td>{{ row.revision ?? '' }}</td>
          <td>
            <button
              type="button"
              :data-testid="`edit-btn-${displayKeyOf(row)}`"
              @click="beginEditRow(row, cellTextOf(row, 'value'))"
            >
              Править
            </button>
          </td>
        </tr>
      </tbody>
    </table>
  </section>
</template>

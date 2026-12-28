<script setup lang="ts">
import { computed, nextTick, ref } from 'vue';
import {
  formatExactMoney,
  LEGACY_MAX_PASTE_ROWS,
  type O11SimulatedPasteServer,
  type PasteAttemptStore,
  type PasteCapability,
  PasteFormController,
} from './typedPaste';

const props = defineProps<{
  server: O11SimulatedPasteServer;
  store: PasteAttemptStore;
  initialOrgId?: string;
  documentId?: string;
  instanceId?: string;
}>();

const controller = new PasteFormController({
  server: props.server,
  store: props.store,
  ...(props.initialOrgId !== undefined ? { orgId: props.initialOrgId } : {}),
  ...(props.documentId !== undefined ? { documentId: props.documentId } : {}),
  ...(props.instanceId !== undefined ? { instanceId: props.instanceId } : {}),
});

const revisionTick = ref(0);
const cellInputRef = ref<HTMLInputElement | null>(null);
const retryBtnRef = ref<HTMLButtonElement | null>(null);

const snapshot = computed(() => {
  void revisionTick.value;
  return { ...controller.state };
});

const formattedTotal = computed(() => formatExactMoney(snapshot.value.committedTotal));

const targetCellValue = computed(() => {
  const target = snapshot.value.focusTargetCell;
  if (!target) return '';
  const line = snapshot.value.rawTsv.split('\n')[target.rowIndex - 1] ?? '';
  const colIdx = target.column === 'qty' ? 0 : 1;
  return line.split('\t')[colIdx] ?? '';
});

function refresh(): void {
  revisionTick.value += 1;
}

function setCapability(cap: PasteCapability): void {
  controller.setCapability(cap);
  refresh();
}

function onTsvInput(event: Event): void {
  const target = event.target as HTMLTextAreaElement;
  controller.stageTsv(target.value);
  refresh();
}

function onCellCorrectionInput(event: Event): void {
  const target = event.target as HTMLInputElement;
  const focus = controller.state.focusTargetCell;
  if (!focus) return;
  const colIdx = focus.column === 'qty' ? 1 : 2;
  controller.applyCellCorrection(focus.rowIndex, colIdx, target.value);
  refresh();
}

async function jumpToErrorCell(): Promise<void> {
  await nextTick();
  cellInputRef.value?.focus();
}

async function submit(): Promise<void> {
  await controller.submitPaste();
  refresh();
  if (controller.state.status === 'unknown_outcome') {
    await nextTick();
    retryBtnRef.value?.focus();
  }
}

async function replayPending(): Promise<void> {
  await controller.submitPaste({ reusePendingOp: true });
  refresh();
}

async function checkOutcome(): Promise<void> {
  await controller.queryPendingOutcome();
  refresh();
}

function switchOrganization(nextOrgId: string): void {
  controller.switchOrg(nextOrgId);
  refresh();
}

defineExpose({
  controller,
  refresh,
  setCapability,
  submit,
  replayPending,
  checkOutcome,
  jumpToErrorCell,
  switchOrganization,
});
</script>

<template>
  <section data-testid="o11-paste-workbench">
    <header data-testid="o11-header">
      <span data-testid="o11-org">{{ controller.orgId }}</span>
      <span data-testid="o11-status" :data-status="snapshot.status">{{ snapshot.status }}</span>
      <span data-testid="o11-revision">rev={{ snapshot.knownRevision }}</span>
      <span data-testid="o11-applied-rows">rows={{ snapshot.appliedRows }}</span>
      <span data-testid="o11-total">{{ formattedTotal }}</span>
      <span v-if="snapshot.lastReplayed" data-testid="o11-replayed">replayed=true</span>
      <button type="button" data-testid="btn-cap-legacy" @click="setCapability('legacy')">
        Старый профиль (≤ {{ LEGACY_MAX_PASTE_ROWS }})
      </button>
      <button type="button" data-testid="btn-cap-extended" @click="setCapability('extended')">
        Расширенный профиль
      </button>
      <button type="button" data-testid="btn-submit-paste" @click="submit">Вставить</button>
      <button
        v-if="snapshot.pendingClientOpId"
        ref="retryBtnRef"
        type="button"
        data-testid="btn-replay-pending"
        @click="replayPending"
      >
        Повторить с тем же ключом
      </button>
      <button
        v-if="snapshot.pendingClientOpId"
        type="button"
        data-testid="btn-check-outcome"
        @click="checkOutcome"
      >
        Проверить исход
      </button>
    </header>

    <div data-testid="o11-message" role="status">{{ snapshot.statusMessage }}</div>

    <div v-if="snapshot.lastRejection && snapshot.focusTargetCell" data-testid="o11-error-jump">
      <button type="button" data-testid="btn-jump-error-cell" @click="jumpToErrorCell">
        Перейти к строке {{ snapshot.focusTargetCell.rowIndex }} ({{ snapshot.focusTargetCell.column }})
      </button>
      <input
        ref="cellInputRef"
        data-testid="input-error-cell"
        :value="targetCellValue"
        @input="onCellCorrectionInput"
      />
    </div>

    <textarea
      data-testid="o11-tsv-buffer"
      :value="snapshot.rawTsv"
      @input="onTsvInput"
    />
  </section>
</template>


static KuString ku_map_string(KuValue owned) {
  if (owned.tag != KU_STR) {
    ku_value_drop(&owned);
    fputs("invalid string map value\n", stderr);
    exit(1);
  }
  return owned.as.s;
}

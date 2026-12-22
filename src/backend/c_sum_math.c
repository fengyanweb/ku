/* Keep operation IDs in sync with ir::union::numeric. Both inputs are
 * materialized once. Integer pairs never pass through floating point. */
static KuValue __ku_union_math(int op, KuValue a, KuValue b) {
  uint32_t status = KU_INT_OK;
  if (a.tag == KU_INT && b.tag == KU_INT) {
    int64_t x = a.as.i, y = b.as.i, result = 0;
    switch (op) {
      case 0: status = ku_int_add(x, y, &result); break;
      case 1: status = ku_int_sub(x, y, &result); break;
      case 2: status = ku_int_mul(x, y, &result); break;
      case 3: status = ku_int_div(x, y, &result); break;
      case 4: status = ku_int_rem(x, y, &result); break;
      case 5: return ku_v_bool(x < y);
      case 6: return ku_v_bool(x <= y);
      case 7: return ku_v_bool(x > y);
      case 8: return ku_v_bool(x >= y);
      default: goto fail;
    }
    if (status == KU_INT_OK) return ku_v_int(result);
  } else if ((a.tag == KU_INT || a.tag == KU_FLOAT) &&
             (b.tag == KU_INT || b.tag == KU_FLOAT)) {
    double x = a.tag == KU_FLOAT ? a.as.f : (double)a.as.i;
    double y = b.tag == KU_FLOAT ? b.as.f : (double)b.as.i;
    switch (op) {
      case 0: return ku_v_float(x + y);
      case 1: return ku_v_float(x - y);
      case 2: return ku_v_float(x * y);
      case 3:
        if (y != 0.0) return ku_v_float(x / y);
        status = KU_INT_DIV_ZERO;
        break;
      case 5: return ku_v_bool(x < y);
      case 6: return ku_v_bool(x <= y);
      case 7: return ku_v_bool(x > y);
      case 8: return ku_v_bool(x >= y);
    }
  }
fail:
  {
    if (status != KU_INT_OK) {
      __ku_sync_raise_math(status);
      return (KuValue){0};
    }
    const char* msg = "expected numeric operands";
    __ku_sync_raise_http_json((const uint8_t*)msg, strlen(msg));
    return (KuValue){0};
  }
}

#ifndef KU_GRAPH_TREE_STREAM_H
#define KU_GRAPH_TREE_STREAM_H
/* Private ku-graph bridge, separate from all user executables.
 * root is canonical and absolute. paths comes from packages/tree.ku collect:
 * exact, newline-terminated, depth-first names of the regular files.
 * Returns 64 lowercase hex digits followed by the ASCII provider line, or
 * an owned error beginning with '!'. NULL signals allocation failure. */
char *ku_tree_hash(const char *root, const char *paths);
void ku_tree_free(char *value);
int ku_tree_stage_c(const char *root, const char *paths, const char *dest);
#endif

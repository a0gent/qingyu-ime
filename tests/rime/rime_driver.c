/* 极简 librime 命令行驱动：按行读命令，用真实的 librime + librime-lua 跑我们的配置。
 *   driver <shared_dir> <user_dir>
 *   keys <序列>   rime 键序列，如 nihao{space}、{Shift_L}{Release+Shift_L}
 *   opt <名> <0|1>   sleep <毫秒>   show   quit
 * show 输出：C|上屏  P|预编辑  H|页号|高亮  K|序号|候选|注释  A|ascii_mode|ascii_punct  .  */
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <unistd.h>
#include <rime_api.h>

int main(int argc, char** argv) {
  if (argc != 3) return 2;
  setvbuf(stdout, NULL, _IOLBF, 0);
  RimeApi* api = rime_get_api();
  RIME_STRUCT(RimeTraits, t);
  t.shared_data_dir = argv[1];
  t.user_data_dir = argv[2];
  t.distribution_name = "QingyuTest";
  t.distribution_code_name = "QingyuTest";
  t.distribution_version = "0.3";
  t.app_name = "rime.qingyu-test";
  t.log_dir = argv[2];
  api->setup(&t);
  api->initialize(NULL);
  if (api->start_maintenance(True)) api->join_maintenance_thread();
  api->deploy_config_file("squirrel.yaml", "config_version");
  api->deploy_config_file("weasel.yaml", "config_version");
  RimeSessionId s = api->create_session();
  if (!s) { puts("E|session"); return 1; }
  puts("READY");
  char line[4096], commit[8192] = "";
  while (fgets(line, sizeof line, stdin)) {
    line[strcspn(line, "\n")] = 0;
    if (!strncmp(line, "keys ", 5)) {
      if (!api->simulate_key_sequence(s, line + 5)) puts("E|keys");
      RIME_STRUCT(RimeCommit, c);
      if (api->get_commit(s, &c)) { strncat(commit, c.text, sizeof commit - strlen(commit) - 1); api->free_commit(&c); }
    } else if (!strncmp(line, "opt ", 4)) {
      char name[64]; int v;
      if (sscanf(line + 4, "%63s %d", name, &v) == 2) api->set_option(s, name, v);
    } else if (!strncmp(line, "sleep ", 6)) {
      usleep(1000 * atoi(line + 6));
    } else if (!strcmp(line, "show")) {
      RIME_STRUCT(RimeContext, ctx);
      printf("C|%s\n", commit); commit[0] = 0;
      if (api->get_context(s, &ctx)) {
        printf("P|%s\n", ctx.composition.preedit ? ctx.composition.preedit : "");
        printf("H|%d|%d\n", ctx.menu.page_no, ctx.menu.highlighted_candidate_index);
        for (int i = 0; i < ctx.menu.num_candidates; ++i)
          printf("K|%d|%s|%s\n", i + 1, ctx.menu.candidates[i].text,
                 ctx.menu.candidates[i].comment ? ctx.menu.candidates[i].comment : "");
        api->free_context(&ctx);
      }
      printf("A|%d|%d\n.\n", api->get_option(s, "ascii_mode"), api->get_option(s, "ascii_punct"));
    } else if (!strcmp(line, "quit")) break;
  }
  api->destroy_session(s);
  api->finalize();
  return 0;
}

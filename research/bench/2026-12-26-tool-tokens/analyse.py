"""Print the token distribution and the hot-spots from the extracted tables.

Usage: uv run --no-project --with duckdb python -I analyse.py DATA_DIR OUT.json

One cost unit is the price of one fresh input token. A cache read costs 0.1, a
cache write 1.25 and an output token 5.
"""
import json
import sys

import duckdb

FRICTION = "coalesce(masked is not null or fail_kind in ('shell quoting or heredoc','path not found','command not found','timeout','script syntax error','too large') or fail_kind like 'edit:%', false)"

SETUP = """
create view S as select * from '{base}/sessions.parquet';
create view C0 as select * from '{base}/calls.parquet';
create table C as select *, 6.25*args_tokens + 0.1*args_tokens*turns_left as args_cost,
    1.25*result_tokens + 0.1*result_tokens*turns_left as result_cost, {friction} as friction from C0;
create table M as
  with v as (select session, sum(args_tokens) args, sum((args_tokens+result_tokens)*turns_left) carry, sum(args_cost+result_cost) tools_cost from C group by 1),
  e as (select s.*, v.*exclude(session), prompt_tokens*turns + say_carry + carry as estimate from S s join v using(session) where scaffold like 'swelike%' and used_input > 1000 and turns > 1),
  k as (select config, median(estimate/used_input) as scale from e group by 1)
  select e.*, scale, 1.25*prompt_tokens + 0.1*prompt_tokens*(turns-1) as prompt_cost, 6.25*say_tokens + 0.1*say_carry as say_cost,
    5*greatest(0, coalesce(used_output,0)*scale - args - say_tokens) as hidden_cost from e join k using(config);
create table T as select *, prompt_cost+say_cost+hidden_cost+tools_cost as total from M;
create table F as select config, source, count(*) sessions, avg(resolved) solved, sum(total) total, median(turns) turns from T group by all;
"""

QUERIES = {
    "overall": "select count(*) sessions, count(distinct config) configs, count(distinct task) tasks, sum(calls) calls, median(turns) median_turns from T",
    "components": """with p as (select config, 'task and system prompt' part, sum(prompt_cost) cost from T group by 1 union all select config, 'visible prose', sum(say_cost) from T group by 1
        union all select config, 'hidden reasoning', sum(hidden_cost) from T group by 1
        union all select c.config, kind || ' calls', sum(args_cost) from C c join T using(session) group by all union all select c.config, kind || ' results', sum(result_cost) from C c join T using(session) group by all)
        select part, median(coalesce(cost,0)/total) share, quantile_cont(cost/total,0.1) low, quantile_cont(cost/total,0.9) high from p join F using(config) group by 1 order by share desc""",
    "kinds": """with p as (select c.config, kind, count(*) calls, sum(args_cost+result_cost) cost, sum(result_tokens) result, sum(args_tokens) args from C c join T using(session) group by all),
        n as (select config, sum(calls) all_calls, sum(cost) all_cost, sum(result) all_result, sum(args) all_args from p group by 1)
        select kind, median(calls/all_calls) call_share, median(args/all_args) written_share, median(result/all_result) read_share, median(cost/all_cost) tool_cost_share, median(cost/total) total_cost_share,
        quantile_cont(cost/total,0.1) low, quantile_cont(cost/total,0.9) high from p join n using(config) join F using(config) group by 1 order by total_cost_share desc""",
    "groups": """with p as (select c.config, case when kind in ('read','search','list') then 'find and read' when kind='edit' then 'edit' when kind in ('test','build') then 'test and build' when kind='scratch' then 'probe scripts' when kind='git' then 'git' else 'other' end grp,
        sum(args_cost+result_cost) cost from C c join T using(session) group by all), o as (select config, 'no tool: prompt, prose, reasoning' grp, sum(prompt_cost+say_cost+hidden_cost) cost from T group by 1)
        select grp, median(cost/total) share, median(cost/total) filter (solved>=0.6) share_strong, quantile_cont(cost/total,0.1) low, quantile_cont(cost/total,0.9) high from (from p union all from o) join F using(config) group by 1 order by 2 desc""",
    "harness_edits": """select source, scaffold, count(distinct session) sessions, sum(repeat_shown*result_tokens) filter (kind='read')/sum(result_tokens) filter (kind='read') reread, avg((failed or masked is not null)::int) filter (kind='edit' and pure) edit_failed
        from C join S using(session, source, config) group by all order by 1,2""",
    "read_batches": """with y as (select config, avg((pure and steps>=2)::int) many from C where kind='read' and config in (select config from T) group by 1) select config, many, median(many) over () median_config from y order by 2 desc limit 6""",
    "histogram": """with b as (select c.session, kind, result_cost/F.total weight, 1.0/n.parts part, case when call_result_tokens=0 then 0 else 1+least(8, greatest(0, floor(log2(call_result_tokens/64.0))+1)) end bucket
        from C c join T using(session) join F on F.config=T.config join (select config, count(*) parts from C group by 1) n on n.config=T.config)
        select bucket::int bucket, case bucket when 0 then 'empty' when 1 then '1-63' when 2 then '64-127' when 3 then '128-255' when 4 then '256-511' when 5 then '512-1023' when 6 then '1024-2047' when 7 then '2048-4095' when 8 then '4096-8191' else '8192+' end tokens,
        sum(part)/sum(sum(part)) over () part_share, sum(weight)/sum(sum(weight)) over () cost_share,
        sum(weight) filter (kind='read')/sum(sum(weight)) over () read, sum(weight) filter (kind='search')/sum(sum(weight)) over () search, sum(weight) filter (kind='test')/sum(sum(weight)) over () test,
        sum(weight) filter (kind='scratch')/sum(sum(weight)) over () scratch, sum(weight) filter (kind='git')/sum(sum(weight)) over () git, sum(weight) filter (kind='edit')/sum(sum(weight)) over () edit,
        sum(weight) filter (kind not in ('read','search','test','scratch','git','edit'))/sum(sum(weight)) over () rest from b group by 1,2 order by 1""",
    "sizes": "select kind, count(*) calls, median(call_result_tokens) p50, quantile_cont(call_result_tokens,0.9) p90, quantile_cont(call_result_tokens,0.99) p99 from C join (select session from T) using(session) where pure and kind<>'malformed' group by 1 order by p90 desc",
    "friction": """with p as (select c.config, kind, avg(friction::int) rate, avg((masked is not null and not failed)::int) masked_rate from C c join T using(session) where kind not in ('malformed','mcp') group by all)
        select kind, median(rate) rate, quantile_cont(rate,0.1) low, quantile_cont(rate,0.9) high, median(masked_rate) hidden_by_exit_zero from p group by 1 order by rate desc""",
    "friction_kinds": """select case when fail_kind like 'edit:%' then fail_kind when masked is not null then masked else fail_kind end what, count(distinct (session, call)) calls, count(distinct (session, call)) filter (not failed) exit_zero
        from C join (select session from T) using(session) where friction group by 1 order by 2 desc""",
    "edit_ways": """select way, count(*) edits, count(*)/sum(count(*)) over () share, median(args_tokens) args_p50, quantile_cont(args_tokens,0.9) args_p90, sum(retyped*args_tokens)/sum(args_tokens) retyped,
        count(*) filter (pure) edit_only_calls, avg((failed or masked is not null)::int) filter (pure) failed, avg((coalesce(masked,'')='edit refused: text outside the open window')::int) filter (pure) outside_window,
        avg((coalesce(masked,'') in ('edit script failed','edit refused: text not in file') or coalesce(fail_kind,'')='edit: text not found')::int) filter (pure) text_mismatch, avg((coalesce(masked,'')='command not found')::int) filter (pure) command_missing
        from C join (select session from T) using(session) where kind='edit' and way is not null group by 1 order by 2 desc""",
    "repeats": """select kind, sum(repeat_shown*result_tokens)/sum(result_tokens) seen_before, sum(repeat_written*result_tokens)/sum(result_tokens) written_before from C join (select session from T) using(session)
        where result_tokens>0 and kind in ('read','search','git','test','edit','scratch','list','build') group by 1 order by 2 desc""",
    "hotspots": """with turn as (select c.config, c.session, turn, any_value(context) context, bool_and(kind in ('read','search','list')) nav, bool_and(kind in ('search','list')) look, bool_and(kind='read') pure_read, bool_or(friction) friction,
            bool_or(kind='malformed') malformed, sum(args_cost+result_cost) own from C c join (select session from T) using(session) group by all),
        priced as (select q.*, 0.1*context + hidden_cost/turns as step, lag(nav) over w prev_nav, lag(look) over w prev_look from turn q join T using(session) window w as (partition by q.session order by turn)),
        a as (select config, sum(step) filter (nav and prev_nav) nav_chain, sum(step) filter (pure_read and prev_look) look_then_read, sum(step+own) filter (friction and not malformed) friction_turns, sum(step+own) filter (malformed) malformed_turns, sum(step) steps from priced group by 1),
        b as (select c.config, sum(repeat_shown*result_cost) repeats, sum(repeat_shown*result_cost) filter (kind='read') repeat_reads, sum(retyped*args_cost) filter (kind='edit') retyped, sum(args_cost) filter (kind='edit') edit_args,
            sum(result_cost*greatest(0,call_result_tokens-1000)/greatest(1,call_result_tokens)) over_1k, sum(result_cost*greatest(0,call_result_tokens-2000)/greatest(1,call_result_tokens)) over_2k,
            sum(result_cost*greatest(0,call_result_tokens-1000)/greatest(1,call_result_tokens)) filter (kind in ('test','build','scratch')) run_over_1k,
            sum(result_cost*greatest(0,call_result_tokens-1000)/greatest(1,call_result_tokens)) filter (kind in ('read','search','list')) nav_over_1k, sum(args_cost) filter (kind='scratch') scratch_args from C c join (select session from T) using(session) group by 1),
        u as (unpivot (select a.*, b.*exclude(config), total, solved from a join b using(config) join F using(config)) on nav_chain, look_then_read, friction_turns, malformed_turns, steps, repeats, repeat_reads, retyped, edit_args, over_1k, over_2k, run_over_1k, nav_over_1k, scratch_args into name hotspot value cost)
        select hotspot, median(cost/total) share, median(cost/total) filter (solved>=0.6) share_strong, quantile_cont(cost/total,0.1) low, quantile_cont(cost/total,0.9) high from u group by 1 order by 2 desc""",
    "nav_runs": """with turn as (select c.session, turn, bool_and(kind in ('read','search','list')) nav, bool_and(kind='read') pure_read, bool_and(kind in ('search','list')) look from C c join (select session from T) using(session) group by all),
        x as (select *, lag(nav) over w p, lag(look) over w pl from turn window w as (partition by session order by turn))
        select avg(nav::int) navigation_turns, avg((nav and p)::int) after_navigation, avg(pure_read::int) read_turns, sum((pure_read and pl)::int)/sum(pure_read::int) reads_right_after_search from x""",
    "paired": """with f as (select session, count(distinct call) filter (friction) friction, count(distinct call) filter (friction and kind='edit') edit_friction, sum(repeat_shown*result_tokens) filter (kind='read')/nullif(sum(result_tokens) filter (kind='read'),0) reread,
            sum(result_tokens) filter (kind='read') read_tokens, count(distinct call) filter (kind='edit') edits, count(distinct call) filter (kind='test') tests from C group by 1),
        g as (select config, task, resolved, avg(total) cost, avg(turns) turns, avg(friction/turns) friction, avg(coalesce(edit_friction,0)/greatest(1,edits)) edit_friction, avg(reread) reread, avg(read_tokens) read_tokens, avg(edits) edits, avg(tests) tests from T join f using(session) where resolved is not null group by all),
        p as (select a.config, a.task, a.cost/b.cost cost, a.turns/b.turns turns, a.friction-b.friction friction, a.edit_friction-b.edit_friction edit_friction, a.reread-b.reread reread, a.read_tokens/b.read_tokens read_tokens, a.edits-b.edits edits, a.tests-b.tests tests from g a join g b on a.config=b.config and a.task=b.task and a.resolved=0 and b.resolved=1)
        select count(*) pairs, median(cost) failed_over_solved_cost, median(turns) turns_ratio, avg((cost>1)::int) failed_costs_more, avg(friction) friction_diff, avg(edit_friction) edit_friction_diff, avg(reread) reread_diff, median(read_tokens) read_ratio, avg(edits) edits_diff, avg(tests) tests_diff from p""",
    "configs": """with x as (select c.config, sum(args_cost+result_cost) filter (kind='read') read, sum(args_cost+result_cost) filter (kind='edit') edit, sum(args_cost+result_cost) filter (kind in ('test','build','scratch')) run, avg(friction::int) filter (kind='edit') edit_friction, avg(friction::int) friction,
            sum(repeat_shown*result_tokens) filter (kind='read')/sum(result_tokens) filter (kind='read') reread, sum(retyped*args_tokens) filter (kind='edit')/sum(args_tokens) filter (kind='edit') retyped from C c join (select session from T) using(session) where kind<>'malformed' group by 1),
        w as (select config, mode(way) way from C where kind='edit' and way is not null group by 1)
        select source, config, sessions, solved, turns, read/total read, edit/total edit, run/total run, friction, edit_friction, reread, retyped, way from F join x using(config) join w using(config) order by source, solved desc""",
    "cost_split": """with p as (select config, sum(0.1*estimate) reread, sum(1.25*(prompt_tokens+say_tokens+args+results)) first_send, sum(5*(args+say_tokens)+hidden_cost) written from T join (select session, sum(result_tokens) results from C group by 1) using(session) group by 1)
        select median(reread/(reread+first_send+written)) context_read_again, median(first_send/(reread+first_send+written)) first_send, median(written/(reread+first_send+written)) output from p""",
    "model_against_bill": "select config, count(*) sessions, corr(total/scale*5e-6, used_cost) correlation, median(total/scale*5e-6/used_cost) modelled_over_billed from T where used_cost>0.01 and config like '%opus%' group by 1",
    "model_against_tokens": "select config, median(estimate/used_input) modelled_over_reported from T where config like '%gpt%' group by 1 order by 1",
    "price_sensitivity": """with x as (select session, kind, sum(args_tokens) a, sum(result_tokens) r, sum((args_tokens+result_tokens)*turns_left) kept from C group by all), price(name, write, again, output) as (values ('used here',1.25,0.1,5.0), ('no write fee, output x6',1.0,0.1,6.0), ('cache read x0.25',1.0,0.25,5.0), ('no cache',0.0,1.0,5.0)),
        fixed as (select name, config, sum(write*(prompt_tokens+say_tokens)+again*(prompt_tokens*turns+say_carry)+output*(say_tokens+hidden_cost/5)) base from T, price group by all),
        k as (select name, config, sum(write*(a+r)+again*(kept+a+r)+output*a) filter (kind='read') read, sum(write*(a+r)+again*(kept+a+r)+output*a) filter (kind='edit') edit, sum(write*(a+r)+again*(kept+a+r)+output*a) tools from x join T using(session), price group by all)
        select name, median(read/(base+tools)) read_share, median(edit/(base+tools)) edit_share, median(read/tools) read_share_of_tools from fixed join k using(name, config) group by 1 order by 1""",
    "repeat_read_timing": """with q as (select c.session, turn, bool_or(kind='edit') edits, sum(repeat_shown*result_cost) filter (kind='read') repeat from C c join (select session from T) using(session) group by all),
        w as (select *, lag(edits) over (partition by session order by turn) edit_before, max(edits::int) over (partition by session order by turn rows between unbounded preceding and 1 preceding) any_edit from q)
        select sum(repeat) filter (coalesce(any_edit,0)=0)/sum(repeat) before_first_edit, sum(repeat) filter (edit_before)/sum(repeat) right_after_edit, sum(repeat) filter (not edit_before and any_edit=1)/sum(repeat) later from w""",
    "same_model_two_harnesses": """with q as (select session, sum(repeat_shown*result_tokens) filter (kind='read') repeat, sum(result_tokens) filter (kind='read') read, count(*) filter (kind='edit' and pure) edits, count(*) filter (kind='edit' and pure and (failed or masked is not null)) bad from C group by 1)
        select model, scaffold, count(*) sessions, avg(resolved) solved, median(turns) turns, sum(repeat)/sum(read) reread, sum(bad)/sum(edits) edit_friction from S join q using(session)
        where source='leaderboard' and model in ('claude-opus-4.7','claude-opus-4.8','claude-fable-5') group by all order by 1,2""",
    "cross_check": """with n as (select session, scaffold, source from S), p as (select case when source in ('pi','commons') then source else scaffold end grp, kind, sum(args_cost+result_cost) cost, avg(friction::int) friction, sum(repeat_shown*result_tokens)/sum(result_tokens) seen
        from (select C.*, scaffold from C join n using(session)) group by all) select grp, kind, cost/sum(cost) over (partition by grp) tool_cost_share, friction, seen from p where kind not in ('malformed','mcp') order by grp, 3 desc""",
}


def main(base, out):
    db = duckdb.connect()
    db.execute(SETUP.replace("{base}", base).replace("{friction}", FRICTION))
    results = {}
    for name, query in QUERIES.items():
        answer = db.execute(query)
        columns = [column[0] for column in answer.description]
        rows = [dict(zip(columns, row)) for row in answer.fetchall()]
        results[name] = rows
        print("##", name)
        print(" | ".join(columns))
        for row in rows:
            print(" | ".join(f"{v:.4g}" if isinstance(v, float) else str(v) for v in row.values()))
        print()
    with open(out, "w") as handle:
        json.dump(results, handle, indent=1, default=float)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
